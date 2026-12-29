//! Pure-Rust vertical scroll-capture stitcher for BGRA frames.
//!
//! Designed for manual downward scrolling over browser pages and chat panes:
//! - Detects and excludes fixed top/bottom chrome (toolbars, chat input bars)
//!   so sticky bars appear once in the stitched output instead of repeating.
//! - Tolerates right-side scrollbars and small localized dynamic changes
//!   (blinking carets, clocks, hover highlights, small animations).
//! - Rejects low-confidence matches, blank/solid frames, vertical stripes,
//!   smooth gradients, and repeating periodic textures without mutating state.
//! - Uses a coarse-to-fine row-signature pipeline to avoid full-frame quadratic
//!   complexity and preserves original BGRA bytes verbatim.

use super::Pixels;

const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_DIM: u32 = 16_384;
const MIN_WIDTH: u32 = 16;
const MIN_HEIGHT: u32 = 24;
const MIN_VIEWPORT_H: usize = 24;
const MAX_UNDO_STEPS: usize = 8;
const MAX_UNDO_BYTES: usize = 24 * 1024 * 1024;
const AUTO_MIN_ADDED: u32 = 4;

const COARSE_BINS: usize = 48;
const COARSE_MAX_ROWS: usize = 48;
const COARSE_MAX_STEPS: usize = 400;
const COARSE_TOP_K: usize = 16;

const FINE_MAX_COLS: usize = 256;
const FINE_MAX_ROWS: usize = 160;

const PIXEL_TOL: u16 = 20;
const STATIC_PIXEL_TOL: u16 = 12;
const EDGE_TOL: u16 = 20;
const CLAMP_CAP: u16 = 64;
const MAX_STATIC_BRIDGE: usize = 48;

struct UndoStep {
    prev_h: u32,
    bottom_rows: Vec<u8>,
    prev_frame: Option<Pixels>,
}

impl UndoStep {
    fn bytes(&self) -> usize {
        self.bottom_rows.len() + self.prev_frame.as_ref().map_or(0, |p| p.bgra.len())
    }
}

pub(super) struct Stitch {
    out: Pixels,
    prev: Option<Pixels>,
    undo: Vec<UndoStep>,
    valid: bool,
}

impl Stitch {
    pub(super) fn new(first: Pixels) -> Self {
        let valid = validate_frame(&first).is_ok();
        Self { out: first, prev: None, undo: Vec::new(), valid }
    }

    pub(super) fn push(&mut self, next: Pixels) -> Result<u32, &'static str> {
        self.push_with_mode(next, false)
    }

    pub(super) fn push_auto(&mut self, next: Pixels) -> Result<u32, &'static str> {
        self.push_with_mode(next, true)
    }

    fn push_with_mode(&mut self, next: Pixels, strict: bool) -> Result<u32, &'static str> {
        if !self.valid {
            return Err("initial frame is invalid or exceeds limits");
        }
        validate_frame(&next)?;
        if next.w != self.out.w {
            return Err("frame width mismatch");
        }

        let prev = self.prev.as_ref().unwrap_or(&self.out);
        let outcome = match_frames(prev, &next, strict)?;
        let MatchOutcome::Stitched { top, bottom, overlap, added } = outcome else {
            return Ok(0);
        };

        let new_h = self.out.h.checked_add(added).ok_or("output height overflow")?;
        checked_output_bytes(self.out.w, new_h)?;

        let stride = self.out.w as usize * 4;
        let out_h = self.out.h as usize;
        let hn = next.h as usize;
        let append_start = top + overlap;
        if bottom > out_h || append_start > hn || hn - append_start != added as usize + bottom {
            return Err("internal stitch geometry mismatch");
        }

        let add_bytes = (added as usize).checked_mul(stride).ok_or("output byte size overflow")?;
        self.out.bgra.try_reserve(add_bytes).map_err(|_| "out of memory")?;

        let bottom_bytes = bottom * stride;
        let undo_step = if bottom_bytes + self.prev.as_ref().map_or(0, |p| p.bgra.len()) <= MAX_UNDO_BYTES {
            let mut bottom_rows = Vec::new();
            if bottom_rows.try_reserve_exact(bottom_bytes).is_ok() {
                bottom_rows.extend_from_slice(&self.out.bgra[(out_h - bottom) * stride..out_h * stride]);
                Some(UndoStep { prev_h: self.out.h, bottom_rows, prev_frame: None })
            } else {
                None
            }
        } else {
            None
        };

        // All checks and allocations have succeeded; commit atomically without modifying BGRA bytes.
        self.out.bgra.truncate((out_h - bottom) * stride);
        self.out.bgra.extend_from_slice(&next.bgra[append_start * stride..hn * stride]);
        self.out.h = new_h;
        let old_prev = self.prev.replace(next);
        if let Some(mut step) = undo_step {
            step.prev_frame = old_prev;
            self.record_undo(step);
        } else {
            self.undo.clear();
        }
        Ok(added)
    }

    fn record_undo(&mut self, step: UndoStep) {
        self.undo.push(step);
        let mut total: usize = self.undo.iter().map(UndoStep::bytes).sum();
        while self.undo.len() > MAX_UNDO_STEPS || total > MAX_UNDO_BYTES {
            total = total.saturating_sub(self.undo.remove(0).bytes());
        }
    }

    pub(super) fn undo(&mut self) -> Option<u32> {
        let step = self.undo.pop()?;
        let stride = self.out.w as usize * 4;
        let removed = self.out.h.saturating_sub(step.prev_h);
        let bottom_h = step.bottom_rows.len().checked_div(stride)?;
        let keep_rows = (step.prev_h as usize).saturating_sub(bottom_h);
        self.out.bgra.truncate(keep_rows * stride);
        self.out.bgra.extend_from_slice(&step.bottom_rows);
        self.out.h = step.prev_h;
        self.prev = step.prev_frame;
        Some(removed)
    }

    pub(super) fn thumbnail(&self, max_w: u32, max_h: u32) -> Pixels {
        thumbnail(&self.out, max_w, max_h)
    }

    pub(super) fn finish(self) -> Pixels {
        self.out
    }

    pub(super) fn height(&self) -> u32 {
        self.out.h
    }
}

/// Fast aspect-preserving live preview thumbnail anchored to the newly stitched bottom tail.
pub(super) fn thumbnail(src: &Pixels, max_w: u32, max_h: u32) -> Pixels {
    let Some(expected) = (src.w as usize).checked_mul(src.h as usize).and_then(|n| n.checked_mul(4)) else {
        return Pixels { w: 0, h: 0, bgra: Vec::new() };
    };
    if src.w == 0 || src.h == 0 || max_w == 0 || max_h == 0 || src.bgra.len() < expected {
        return Pixels { w: 0, h: 0, bgra: Vec::new() };
    }
    let sw = src.w as u64;
    let sh = src.h as u64;
    let mw = max_w as u64;
    let mh = max_h as u64;

    let (y_start, slice_h, dw, dh) = if sh * mw >= sw * mh {
        let slice_h = ((sw * mh + mw / 2) / mw).clamp(1, sh);
        (sh - slice_h, slice_h, mw.min(sw), mh.min(slice_h))
    } else {
        let dw = mw.min(sw);
        let dh = ((sh * dw + sw / 2) / sw).clamp(1, mh.min(sh));
        (0, sh, dw, dh)
    };

    let (dw_usize, dh_usize) = (dw as usize, dh as usize);
    let stride = src.w as usize * 4;
    let mut bgra = Vec::with_capacity(dw_usize * dh_usize * 4);

    for dy in 0..dh {
        let sy0 = (y_start + (dy * slice_h) / dh) as usize;
        let sy1 = (y_start + ((dy + 1) * slice_h) / dh).max(sy0 as u64 + 1).min(sh) as usize;
        let y_span = sy1 - sy0;
        let y_steps = y_span.min(4);
        for dx in 0..dw {
            let sx0 = ((dx * sw) / dw) as usize;
            let sx1 = (((dx + 1) * sw) / dw).max(sx0 as u64 + 1).min(sw) as usize;
            let x_span = sx1 - sx0;
            let x_steps = x_span.min(4);

            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for yi in 0..y_steps {
                let yy = sy0 + (yi * y_span) / y_steps;
                let row = yy * stride;
                for xi in 0..x_steps {
                    let xx = sx0 + (xi * x_span) / x_steps;
                    let o = row + xx * 4;
                    sum[0] += src.bgra[o] as u32;
                    sum[1] += src.bgra[o + 1] as u32;
                    sum[2] += src.bgra[o + 2] as u32;
                    count += 1;
                }
            }
            let denom = count.max(1);
            bgra.push((sum[0] / denom) as u8);
            bgra.push((sum[1] / denom) as u8);
            bgra.push((sum[2] / denom) as u8);
            bgra.push(255);
        }
    }
    Pixels { w: dw as u32, h: dh as u32, bgra }
}

enum MatchOutcome {
    Unchanged,
    Stitched { top: usize, bottom: usize, overlap: usize, added: u32 },
}

fn checked_output_bytes(w: u32, h: u32) -> Result<usize, &'static str> {
    if w == 0 || h == 0 {
        return Err("empty frame");
    }
    if w > MAX_DIM || h > MAX_DIM {
        return Err("output exceeds max dimension");
    }
    let bytes = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).ok_or("output byte size overflow")?;
    if bytes > MAX_BYTES {
        return Err("output exceeds 128 MiB limit");
    }
    Ok(bytes)
}

fn validate_frame(p: &Pixels) -> Result<(), &'static str> {
    let expected = checked_output_bytes(p.w, p.h)?;
    if p.bgra.len() != expected {
        return Err("bgra buffer length mismatch");
    }
    if p.w < MIN_WIDTH || p.h < MIN_HEIGHT {
        return Err("frame too small to stitch");
    }
    Ok(())
}

/// Active horizontal range excluding a narrow window border and typical right-side scrollbar.
fn active_x_range(w: usize) -> (usize, usize) {
    if w >= 80 {
        let left = (w / 32).min(4);
        let right = (w / 8).min(32);
        (left, w - right)
    } else {
        (0, w)
    }
}

fn sample_indices(start: usize, end: usize, max_n: usize) -> Vec<usize> {
    let len = end.saturating_sub(start);
    if len == 0 || max_n == 0 {
        return Vec::new();
    }
    if len <= max_n {
        return (start..end).collect();
    }
    let mut out = Vec::with_capacity(max_n);
    for i in 0..max_n {
        let idx = start + (i * (len - 1)) / (max_n - 1);
        out.push(idx);
    }
    out
}

#[inline]
fn bgra_l1(a: &[u8], b: &[u8]) -> u16 {
    (a[0].abs_diff(b[0]) as u16) + (a[1].abs_diff(b[1]) as u16) + (a[2].abs_diff(b[2]) as u16) + (a[3].abs_diff(b[3]) as u16)
}

#[inline]
fn rgb_l1(a: [u8; 3], b: [u8; 3]) -> u16 {
    (a[0].abs_diff(b[0]) as u16) + (a[1].abs_diff(b[1]) as u16) + (a[2].abs_diff(b[2]) as u16)
}

#[derive(Clone, Copy)]
struct StaticRowInfo {
    strict: bool,
    soft_or_caret: bool,
    ui_anchor: bool,
}

fn inspect_static_row(prev: &Pixels, next: &Pixels, yp: usize, yn: usize, yp_adj: Option<usize>, yn_adj: Option<usize>, cols: &[usize]) -> StaticRowInfo {
    let stride = prev.w as usize * 4;
    let rp = &prev.bgra[yp * stride..(yp + 1) * stride];
    let rn = &next.bgra[yn * stride..(yn + 1) * stride];
    let rp_adj = yp_adj.map(|y| &prev.bgra[y * stride..(y + 1) * stride]);
    let rn_adj = yn_adj.map(|y| &next.bgra[y * stride..(y + 1) * stride]);

    let n = cols.len();
    let mut changed = 0usize;
    let mut salient_x = 0usize;
    let mut salient_x_changed = 0usize;
    let mut salient_y = 0usize;
    let mut prev_x = None::<usize>;

    for &x in cols {
        let o = x * 4;
        let p = &rp[o..o + 4];
        let q = &rn[o..o + 4];
        let is_changed = bgra_l1(p, q) > STATIC_PIXEL_TOL;
        if is_changed {
            changed += 1;
        }
        if let Some(px) = prev_x {
            let po = px * 4;
            let gx = bgra_l1(p, &rp[po..po + 4]) > 14 || bgra_l1(q, &rn[po..po + 4]) > 14;
            if gx {
                salient_x += 1;
                if is_changed {
                    salient_x_changed += 1;
                }
            }
        }
        if let (Some(pa), Some(qa)) = (rp_adj, rn_adj) {
            let gy = bgra_l1(p, &pa[o..o + 4]) > 14 || bgra_l1(q, &qa[o..o + 4]) > 14;
            if gy {
                salient_y += 1;
            }
        }
        prev_x = Some(x);
    }

    let strict = changed == 0 || (changed * 200 <= n && salient_x_changed * 5 <= salient_x.max(1));
    let soft = changed * 100 <= n * 8 && salient_x >= 4 && salient_x_changed * 100 <= salient_x * 25;
    let tiny_caret = changed <= 2 && changed * 100 <= n * 2;
    let ui_anchor = salient_x >= 3 || salient_y * 8 >= n;

    StaticRowInfo { strict, soft_or_caret: soft || tiny_caret, ui_anchor }
}

/// Detects contiguous unchanged top and bottom borders (sticky headers/footers),
/// bridging small localized changes (blinking carets, clocks) when bounded by static UI.
fn detect_static_borders(prev: &Pixels, next: &Pixels, cols: &[usize]) -> (usize, usize) {
    let hp = prev.h as usize;
    let hn = next.h as usize;
    let h_min = hp.min(hn);

    // Top scan: y = 0..h_min
    let mut top = 0usize;
    let mut soft_run = 0usize;
    let mut strict_after_soft = 0usize;
    for y in 0..h_min {
        let adj = y.checked_sub(1);
        let info = inspect_static_row(prev, next, y, y, adj, adj, cols);
        if info.strict {
            if soft_run == 0 {
                top = y + 1;
            } else {
                strict_after_soft += 1;
                if info.ui_anchor || strict_after_soft >= 4 {
                    top = y + 1;
                    soft_run = 0;
                    strict_after_soft = 0;
                }
            }
        } else if info.soft_or_caret {
            soft_run += 1;
            strict_after_soft = 0;
            if soft_run > MAX_STATIC_BRIDGE {
                break;
            }
        } else {
            break;
        }
    }

    if top >= h_min {
        return (h_min, 0);
    }

    // Bottom scan: k = 0..(h_min - top)
    let mut bottom = 0usize;
    let mut soft_run = 0usize;
    let mut strict_after_soft = 0usize;
    let max_bottom = h_min - top;
    for k in 0..max_bottom {
        let yp = hp - 1 - k;
        let yn = hn - 1 - k;
        let yp_adj = (yp + 1 < hp).then_some(yp + 1);
        let yn_adj = (yn + 1 < hn).then_some(yn + 1);
        let info = inspect_static_row(prev, next, yp, yn, yp_adj, yn_adj, cols);
        if info.strict {
            if soft_run == 0 {
                bottom = k + 1;
            } else {
                strict_after_soft += 1;
                if info.ui_anchor || strict_after_soft >= 4 {
                    bottom = k + 1;
                    soft_run = 0;
                    strict_after_soft = 0;
                }
            }
        } else if info.soft_or_caret {
            soft_run += 1;
            strict_after_soft = 0;
            if soft_run > MAX_STATIC_BRIDGE {
                break;
            }
        } else {
            break;
        }
    }

    (top, bottom)
}

/// Compact RGB row signatures for fast coarse-to-fine search.
struct RowStrip {
    rows: usize,
    bins: usize,
    data: Vec<[u8; 3]>,
    vact: Vec<u16>,
}

impl RowStrip {
    fn extract(p: &Pixels, y0: usize, y1: usize, x0: usize, x1: usize, max_bins: usize) -> Self {
        let rows = y1.saturating_sub(y0);
        let aw = x1.saturating_sub(x0);
        let bins = aw.min(max_bins).max(1);
        let stride = p.w as usize * 4;
        let mut data = vec![[0u8; 3]; rows * bins];
        let mut vact = vec![0u16; rows];

        // Precompute up to 2 sample x-offsets per bin for cheap anti-aliased subsampling.
        let mut bin_xs = Vec::with_capacity(bins);
        for b in 0..bins {
            let bx0 = x0 + (b * aw) / bins;
            let bx1 = x0 + (((b + 1) * aw) / bins).max((b * aw) / bins + 1);
            let span = bx1 - bx0;
            if span >= 3 {
                bin_xs.push((bx0 + span / 3, bx0 + (2 * span) / 3));
            } else {
                let mid = bx0 + span / 2;
                bin_xs.push((mid, mid));
            }
        }

        for r in 0..rows {
            let row = &p.bgra[(y0 + r) * stride..(y0 + r + 1) * stride];
            let dst = &mut data[r * bins..(r + 1) * bins];
            for (b, &(xa, xb)) in bin_xs.iter().enumerate() {
                let oa = xa * 4;
                if xa == xb {
                    dst[b] = [row[oa], row[oa + 1], row[oa + 2]];
                } else {
                    let ob = xb * 4;
                    dst[b] = [((row[oa] as u16 + row[ob] as u16) >> 1) as u8, ((row[oa + 1] as u16 + row[ob + 1] as u16) >> 1) as u8, ((row[oa + 2] as u16 + row[ob + 2] as u16) >> 1) as u8];
                }
            }
            if r > 0 {
                let mut act = 0u32;
                let prev_row = &data[(r - 1) * bins..r * bins];
                let cur_row = &data[r * bins..(r + 1) * bins];
                for b in 0..bins {
                    let d = rgb_l1(cur_row[b], prev_row[b]);
                    if d > EDGE_TOL {
                        act += 1;
                    }
                }
                vact[r] = act.min(u16::MAX as u32) as u16;
            }
        }

        Self { rows, bins, data, vact }
    }

    fn downsample(&self, ds: usize) -> Self {
        if ds <= 1 {
            return Self { rows: self.rows, bins: self.bins, data: self.data.clone(), vact: self.vact.clone() };
        }
        let rows = self.rows / ds;
        let bins = self.bins;
        let mut data = vec![[0u8; 3]; rows * bins];
        let mut vact = vec![0u16; rows];
        let denom = ds as u32;

        for cr in 0..rows {
            let base = cr * ds;
            for b in 0..bins {
                let mut s = [0u32; 3];
                for k in 0..ds {
                    let px = self.data[(base + k) * bins + b];
                    s[0] += px[0] as u32;
                    s[1] += px[1] as u32;
                    s[2] += px[2] as u32;
                }
                data[cr * bins + b] = [(s[0] / denom) as u8, (s[1] / denom) as u8, (s[2] / denom) as u8];
            }
            if cr > 0 {
                let mut act = 0u32;
                let prev_row = &data[(cr - 1) * bins..cr * bins];
                let cur_row = &data[cr * bins..(cr + 1) * bins];
                for b in 0..bins {
                    if rgb_l1(cur_row[b], prev_row[b]) > 14 {
                        act += 1;
                    }
                }
                vact[cr] = act.min(u16::MAX as u32) as u16;
            }
        }

        Self { rows, bins, data, vact }
    }

    /// Weighted clamped L1 error for aligning `self[rows - ov .. rows]` with `other[0 .. ov]`.
    fn score_overlap(&self, other: &Self, ov: usize, max_sample_rows: usize) -> f32 {
        let bins = self.bins;
        let n_rows = ov.min(max_sample_rows).max(1);
        let p_base = self.rows - ov;
        let mut weighted_err = 0u64;
        let mut total_weight = 0u64;
        let mut active_rows = 0usize;

        for i in 0..n_rows {
            let r = sample_row(i, n_rows, ov);
            let pr = p_base + r;
            let nr = r;
            let prow = &self.data[pr * bins..(pr + 1) * bins];
            let nrow = &other.data[nr * bins..(nr + 1) * bins];

            let mut row_err = 0u32;
            for b in 0..bins {
                row_err += rgb_l1(prow[b], nrow[b]).min(CLAMP_CAP) as u32;
            }
            let is_active = self.vact[pr] > 0 || other.vact[nr] > 0;
            if is_active {
                active_rows += 1;
            }
            let w = if is_active { 4u64 } else { 1u64 };
            weighted_err += w * row_err as u64;
            total_weight += w * bins as u64;
        }

        let base = weighted_err as f32 / total_weight.max(1) as f32;
        if active_rows == 0 {
            base + 24.0
        } else {
            base
        }
    }
}

// Uniform strides can miss every horizontal edge in a grid or line of text.
// Take one sample per band with a deterministic scrambled offset. Both
// images use the same row, and small overlaps still inspect every row.
#[inline]
fn sample_row(i: usize, count: usize, height: usize) -> usize {
    if height == count {
        return i;
    }
    let lo = i * height / count;
    let width = (i + 1) * height / count - lo;
    let n = (i as u32).wrapping_mul(0x9e37_79b9);
    let fraction = (n ^ (n >> 16)).wrapping_mul(0x85eb_ca6b) >> 16;
    lo + ((width * fraction as usize) >> 16)
}

/// Finds diverse candidate overlaps using a bounded coarse pyramid followed by 1px basin refinement.
fn find_candidate_overlaps(prev_strip: &RowStrip, next_strip: &RowStrip, min_ov: usize, max_ov: usize) -> Vec<usize> {
    let v_max = prev_strip.rows.max(next_strip.rows);
    let ds = if v_max <= COARSE_MAX_STEPS {
        1
    } else if v_max <= COARSE_MAX_STEPS * 2 {
        2
    } else if v_max <= COARSE_MAX_STEPS * 4 {
        4
    } else {
        (v_max / COARSE_MAX_STEPS).max(4)
    };

    let p_c = prev_strip.downsample(ds);
    let n_c = next_strip.downsample(ds);
    let rem = prev_strip.rows - p_c.rows * ds;
    let min_ov_c = (min_ov.saturating_sub(rem) / ds).max(1);
    let max_ov_c = (max_ov.saturating_sub(rem) / ds + 1).min(p_c.rows).min(n_c.rows);

    let mut refined_candidates = Vec::with_capacity(COARSE_TOP_K + 4);

    if min_ov_c <= max_ov_c {
        let len = max_ov_c - min_ov_c + 1;
        let mut scores = Vec::with_capacity(len);
        for ov_c in min_ov_c..=max_ov_c {
            scores.push((ov_c, p_c.score_overlap(&n_c, ov_c, COARSE_MAX_ROWS)));
        }

        // Collect local minima first, then fall back to globally best scores.
        let mut peaks: Vec<(usize, f32)> = Vec::new();
        for i in 0..scores.len() {
            let s = scores[i].1;
            let left_ok = i == 0 || s <= scores[i - 1].1;
            let right_ok = i + 1 == scores.len() || s <= scores[i + 1].1;
            if left_ok && right_ok {
                peaks.push(scores[i]);
            }
        }
        peaks.sort_by(|a, b| a.1.total_cmp(&b.1));

        let nms_radius = if ds == 1 { 4 } else { 2 };
        let mut chosen_c: Vec<usize> = Vec::with_capacity(COARSE_TOP_K);
        for (ov_c, _) in peaks {
            if chosen_c.iter().all(|&c| c.abs_diff(ov_c) >= nms_radius) {
                chosen_c.push(ov_c);
                if chosen_c.len() >= COARSE_TOP_K {
                    break;
                }
            }
        }
        if chosen_c.len() < COARSE_TOP_K {
            let mut all_sorted = scores;
            all_sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (ov_c, _) in all_sorted {
                if chosen_c.iter().all(|&c| c.abs_diff(ov_c) >= nms_radius) {
                    chosen_c.push(ov_c);
                    if chosen_c.len() >= COARSE_TOP_K {
                        break;
                    }
                }
            }
        }

        // Refine each coarse basin to exact 1px overlap on the full-resolution strip.
        for ov_c in chosen_c {
            if ds == 1 {
                if ov_c >= min_ov && ov_c <= max_ov {
                    refined_candidates.push(ov_c);
                }
            } else {
                let center = ov_c * ds + rem;
                let pad = ds + 1;
                let lo = center.saturating_sub(pad).max(min_ov);
                let hi = (center + pad).min(max_ov);
                let mut best_ov = lo;
                let mut best_s = f32::INFINITY;
                for ov in lo..=hi {
                    let s = prev_strip.score_overlap(next_strip, ov, COARSE_MAX_ROWS);
                    if s < best_s {
                        best_s = s;
                        best_ov = ov;
                    }
                }
                refined_candidates.push(best_ov);
            }
        }
    }

    // Always probe tiny scroll offsets (dy = 1..=8) so subtle manual nudges are never missed.
    let small_lo = max_ov.saturating_sub(ds.max(8)).max(min_ov);
    if small_lo <= max_ov {
        let mut best_small = max_ov;
        let mut best_s = f32::INFINITY;
        for ov in small_lo..=max_ov {
            let s = prev_strip.score_overlap(next_strip, ov, COARSE_MAX_ROWS);
            if s < best_s {
                best_s = s;
                best_small = ov;
            }
        }
        refined_candidates.push(best_small);
    }

    refined_candidates.sort_unstable();
    refined_candidates.dedup();
    refined_candidates
}

#[derive(Clone, Copy, Debug)]
struct FineScore {
    ov: usize,
    total_px: usize,
    inlier_rate: f64,
    clamped_err: f64,
    vedge_count: usize,
    vedge_rows: usize,
    vedge_inlier_rate: f64,
    vedge_clamped_err: f64,
    good_row_rate: f64,
    score: f64,
}

fn eval_fine_pair(prev: &Pixels, next: &Pixels, prev_y0: usize, next_y0: usize, ov: usize, cols: &[usize]) -> FineScore {
    let stride = prev.w as usize * 4;
    let n_cols = cols.len();
    let n_rows = ov.min(FINE_MAX_ROWS);

    let mut total_px = 0usize;
    let mut inliers = 0usize;
    let mut clamped_sum = 0u64;
    let mut vedge_count = 0usize;
    let mut vedge_inliers = 0usize;
    let mut vedge_clamped_sum = 0u64;
    let mut vedge_rows = 0usize;
    let mut good_rows = 0usize;
    let row_vedge_min = (n_cols / 64).max(2);

    for i in 0..n_rows {
        let dy = sample_row(i, n_rows, ov);
        let yp = prev_y0 + dy;
        let yn = next_y0 + dy;
        let rp = &prev.bgra[yp * stride..(yp + 1) * stride];
        let rn = &next.bgra[yn * stride..(yn + 1) * stride];
        let has_above = dy > 0;
        let rp_up = if has_above { &prev.bgra[(yp - 1) * stride..yp * stride] } else { rp };
        let rn_up = if has_above { &next.bgra[(yn - 1) * stride..yn * stride] } else { rn };

        let mut row_inliers = 0usize;
        let mut row_vedges = 0usize;

        for &x in cols {
            let o = x * 4;
            let p = &rp[o..o + 4];
            let q = &rn[o..o + 4];
            let d = bgra_l1(p, q);
            let cd = d.min(CLAMP_CAP) as u64;
            let ok = d <= PIXEL_TOL;

            total_px += 1;
            clamped_sum += cd;
            if ok {
                inliers += 1;
                row_inliers += 1;
            }

            if has_above {
                let gp = bgra_l1(p, &rp_up[o..o + 4]);
                let gn = bgra_l1(q, &rn_up[o..o + 4]);
                if gp > EDGE_TOL || gn > EDGE_TOL {
                    vedge_count += 1;
                    row_vedges += 1;
                    vedge_clamped_sum += cd;
                    if ok {
                        vedge_inliers += 1;
                    }
                }
            }
        }

        if row_inliers * 100 >= n_cols * 80 {
            good_rows += 1;
        }
        if row_vedges >= row_vedge_min {
            vedge_rows += 1;
        }
    }

    let total_f = total_px.max(1) as f64;
    let inlier_rate = inliers as f64 / total_f;
    let clamped_err = clamped_sum as f64 / total_f;
    let good_row_rate = good_rows as f64 / n_rows.max(1) as f64;

    let (vedge_inlier_rate, vedge_clamped_err) = if vedge_count > 0 { (vedge_inliers as f64 / vedge_count as f64, vedge_clamped_sum as f64 / vedge_count as f64) } else { (0.0, CLAMP_CAP as f64) };

    let score = 0.7 * vedge_clamped_err + 0.3 * clamped_err;
    FineScore { ov, total_px, inlier_rate, clamped_err, vedge_count, vedge_rows, vedge_inlier_rate, vedge_clamped_err, good_row_rate, score }
}

fn looks_scrolled_upward((prev, prev_strip): (&Pixels, &RowStrip), (next, next_strip): (&Pixels, &RowStrip), top: usize, bottom: usize, min_ov: usize, fine_cols: &[usize], dy0: FineScore) -> bool {
    let vp = prev_strip.rows;
    let vn = next_strip.rows;
    let max_ov = vn.min(vp.saturating_sub(1));
    if max_ov < min_ov {
        return false;
    }
    let hn = next.h as usize;
    let candidates = find_candidate_overlaps(next_strip, prev_strip, min_ov, max_ov);
    let Some(best) = candidates.into_iter().map(|ov| eval_fine_pair(next, prev, hn - bottom - ov, top, ov, fine_cols)).min_by(|a, b| a.score.total_cmp(&b.score)) else {
        return false;
    };
    let min_vedge_rows = if best.ov < 20 { 3 } else { 4 };
    let min_vedge_px = (best.total_px / 1000).max(24);
    let beats_dy0 = dy0.score >= best.score + 4.0 || (best.vedge_inlier_rate >= dy0.vedge_inlier_rate + 0.12 && dy0.score >= best.score + 2.0);
    best.vedge_rows >= min_vedge_rows && best.vedge_count >= min_vedge_px && best.inlier_rate >= 0.84 && best.vedge_inlier_rate >= 0.78 && best.good_row_rate >= 0.80 && best.score <= 9.5 && beats_dy0
}

fn match_frames(prev: &Pixels, next: &Pixels, strict: bool) -> Result<MatchOutcome, &'static str> {
    let w = prev.w as usize;
    let hp = prev.h as usize;
    let hn = next.h as usize;
    let (x0, x1) = active_x_range(w);
    let fine_cols = sample_indices(x0, x1, FINE_MAX_COLS);
    if fine_cols.len() < 8 {
        return Err("active horizontal region too narrow");
    }

    let (top, bottom) = detect_static_borders(prev, next, &fine_cols);
    let h_min = hp.min(hn);
    if top + bottom > h_min.saturating_sub(MIN_VIEWPORT_H) {
        if (top + bottom) * 100 >= h_min * 75 {
            return Ok(MatchOutcome::Unchanged);
        }
        return Err("scrollable region too small");
    }

    let vp = hp - top - bottom;
    let vn = hn - top - bottom;
    let v_min = vp.min(vn);
    if v_min < MIN_VIEWPORT_H {
        return Err("scrollable region too small");
    }

    // Evaluate zero-scroll alignment inside the active viewport.
    let dy0 = eval_fine_pair(prev, next, top, top, v_min, &fine_cols);
    if dy0.inlier_rate >= 0.96 && dy0.clamped_err <= 2.5 && (dy0.vedge_count == 0 || dy0.vedge_inlier_rate >= 0.90) {
        return Ok(MatchOutcome::Unchanged);
    }

    let min_ov = (v_min / 8).clamp(16, 64).min(v_min / 2).max(12);
    let max_ov = vp.min(vn.saturating_sub(1));
    if max_ov < min_ov {
        return if dy0.inlier_rate >= 0.90 { Ok(MatchOutcome::Unchanged) } else { Err("insufficient overlap search range") };
    }

    let prev_strip = RowStrip::extract(prev, top, hp - bottom, x0, x1, COARSE_BINS);
    let next_strip = RowStrip::extract(next, top, hn - bottom, x0, x1, COARSE_BINS);
    let candidates = find_candidate_overlaps(&prev_strip, &next_strip, min_ov, max_ov);
    if candidates.is_empty() {
        return Err("no overlap candidates");
    }

    let mut evaluated: Vec<FineScore> = candidates.into_iter().map(|ov| eval_fine_pair(prev, next, hp - bottom - ov, top, ov, &fine_cols)).collect();
    evaluated.sort_by(|a, b| a.score.total_cmp(&b.score));

    // Local 1px polish around the best coarse-refined candidate in case subsampling was off by 1-2px.
    let initial_best_ov = evaluated[0].ov;
    for delta in [-2isize, -1, 1, 2, -3, 3, -4, 4, -6, 6, -8, 8, -12, 12, -16, 16] {
        let cand = initial_best_ov as isize + delta;
        if cand >= min_ov as isize && cand <= max_ov as isize {
            let ov = cand as usize;
            if evaluated.iter().all(|e| e.ov != ov) {
                evaluated.push(eval_fine_pair(prev, next, hp - bottom - ov, top, ov, &fine_cols));
            }
        }
    }
    evaluated.sort_by(|a, b| a.score.total_cmp(&b.score));
    if evaluated[0].ov != initial_best_ov {
        let refined_ov = evaluated[0].ov;
        for delta in [-6isize, -4, -3, -2, -1, 1, 2, 3, 4, 6] {
            let cand = refined_ov as isize + delta;
            if cand >= min_ov as isize && cand <= max_ov as isize {
                let ov = cand as usize;
                if evaluated.iter().all(|e| e.ov != ov) {
                    evaluated.push(eval_fine_pair(prev, next, hp - bottom - ov, top, ov, &fine_cols));
                }
            }
        }
        evaluated.sort_by(|a, b| a.score.total_cmp(&b.score));
    }
    let best = evaluated[0];

    // If dy=0 already matches strongly (e.g. small animated widget with no scrolling)
    // and no downward shift clearly beats it, treat as unchanged.
    if dy0.inlier_rate >= 0.85 && dy0.vedge_count >= 24 && dy0.vedge_inlier_rate >= 0.78 && dy0.score <= 8.0 && dy0.score <= best.score + 2.0 {
        return Ok(MatchOutcome::Unchanged);
    }

    // 1. Structure / texture sufficiency (rejects blank, vertical stripes, smooth gradients, 1px line).
    let min_vedge_rows = if best.ov < 20 { 3 } else { 4 };
    let min_vedge_px = (best.total_px / 1000).max(24);
    if best.vedge_rows < min_vedge_rows || best.vedge_count < min_vedge_px {
        if looks_scrolled_upward((prev, &prev_strip), (next, &next_strip), top, bottom, min_ov, &fine_cols, dy0) {
            return Err("scrolled upward");
        }
        return Err("insufficient vertical texture in overlap");
    }

    // 2. Match quality (tolerates small localized dynamic regions & minor AA jitter).
    let (min_inlier, min_vedge_inlier, min_good_row, max_clamped, max_vedge_clamped, max_score) = if strict { (0.84, 0.78, 0.80, 8.5, 11.5, 9.5) } else { (0.80, 0.72, 0.75, 10.0, 14.0, 12.0) };
    if best.inlier_rate < min_inlier
        || best.vedge_inlier_rate < min_vedge_inlier
        || best.good_row_rate < min_good_row
        || best.clamped_err > max_clamped
        || best.vedge_clamped_err > max_vedge_clamped
        || best.score > max_score
    {
        if looks_scrolled_upward((prev, &prev_strip), (next, &next_strip), top, bottom, min_ov, &fine_cols, dy0) {
            return Err("scrolled upward");
        }
        return Err("low overlap confidence");
    }

    // 3. Must clearly outperform zero-scroll alignment.
    let beats_dy0 = dy0.score >= best.score + 4.0 || (best.vedge_inlier_rate >= dy0.vedge_inlier_rate + 0.12 && dy0.score >= best.score + 2.0);
    if !beats_dy0 {
        return if dy0.inlier_rate >= 0.85 && dy0.score <= 10.0 { Ok(MatchOutcome::Unchanged) } else { Err("ambiguous against zero-scroll alignment") };
    }

    // 4. Global uniqueness against competing shifts (rejects repeating textures / identical rows).
    if let Some(runner_up) = evaluated.iter().find(|e| e.ov.abs_diff(best.ov) >= 4) {
        let margin_ok = runner_up.score >= best.score + 5.0 && runner_up.score >= best.score * 1.5;
        let edge_gap_ok = best.vedge_inlier_rate >= runner_up.vedge_inlier_rate + 0.12 || runner_up.score >= best.score + 12.0;
        if !(margin_ok && edge_gap_ok) {
            return Err("ambiguous or repetitive overlap");
        }
    }

    // 5. Fine-periodicity & flat-valley check (rejects period 1..3 stripes & smooth ramps).
    let score_at = |ov: usize| -> Option<f64> { evaluated.iter().find(|e| e.ov == ov).map(|e| e.score) };
    for p in 2usize..=3 {
        let plus_p = best.ov.checked_add(p).and_then(score_at);
        let minus_p = best.ov.checked_sub(p).and_then(score_at);
        let plus_2p = best.ov.checked_add(2 * p).and_then(score_at);
        let minus_2p = best.ov.checked_sub(2 * p).and_then(score_at);
        let periodic_fwd = matches!((plus_p, plus_2p), (Some(s1), Some(s2)) if s1 <= best.score + 1.5 && s2 <= best.score + 1.5);
        let periodic_bwd = matches!((minus_p, minus_2p), (Some(s1), Some(s2)) if s1 <= best.score + 1.5 && s2 <= best.score + 1.5);
        let periodic_both = matches!((minus_p, plus_p), (Some(s1), Some(s2)) if s1 <= best.score + 1.5 && s2 <= best.score + 1.5);
        if periodic_fwd || periodic_bwd || periodic_both {
            return Err("fine periodic texture detected");
        }
    }
    if let (Some(sm1), Some(sp1)) = (best.ov.checked_sub(1).and_then(score_at), best.ov.checked_add(1).and_then(score_at)) {
        let flat_inner = sm1 <= best.score + 0.8 && sp1 <= best.score + 0.8;
        let flat_outer = best.ov.checked_sub(2).and_then(score_at).is_some_and(|s| s <= best.score + 1.2) && best.ov.checked_add(2).and_then(score_at).is_some_and(|s| s <= best.score + 1.2);
        if flat_inner && flat_outer {
            return Err("flat overlap valley (low distinctiveness)");
        }
    }

    let added = vn.saturating_sub(best.ov);
    if added == 0 {
        return Ok(MatchOutcome::Unchanged);
    }
    let added = u32::try_from(added).map_err(|_| "added row count overflow")?;
    if strict && added < AUTO_MIN_ADDED {
        return Ok(MatchOutcome::Unchanged);
    }

    Ok(MatchOutcome::Stitched { top, bottom, overlap: best.ov, added })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_solid(w: u32, h: u32, px: [u8; 4]) -> Pixels {
        let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..(w as usize * h as usize) {
            bgra.extend_from_slice(&px);
        }
        Pixels { w, h, bgra }
    }

    #[inline]
    fn set_px(img: &mut Pixels, x: u32, y: u32, px: [u8; 4]) {
        if x < img.w && y < img.h {
            let o = (y as usize * img.w as usize + x as usize) * 4;
            img.bgra[o..o + 4].copy_from_slice(&px);
        }
    }

    fn fill_rect(img: &mut Pixels, x: u32, y: u32, rw: u32, rh: u32, px: [u8; 4]) {
        let x1 = (x + rw).min(img.w);
        let y1 = (y + rh).min(img.h);
        for yy in y..y1 {
            let row = yy as usize * img.w as usize;
            for xx in x..x1 {
                let o = (row + xx as usize) * 4;
                img.bgra[o..o + 4].copy_from_slice(&px);
            }
        }
    }

    /// Generates a rich synthetic chat/browser document with non-repeating cards, avatars,
    /// varied text-like strokes, and unique BGRA bytes (including distinct alpha/color bytes).
    fn make_synthetic_doc(w: u32, h: u32) -> Pixels {
        let mut doc = make_solid(w, h, [0xf6, 0xf4, 0xf2, 0xff]);
        let mut y = 10u32;
        let mut idx = 0u32;
        while y + 28 < h {
            let hash = idx.wrapping_mul(2654435761) ^ (idx << 7);
            let card_h = 34 + (hash % 44);
            if y + card_h >= h {
                break;
            }
            let right_aligned = (hash & 1) != 0;
            let bubble_w = (w / 3) + (hash % (w / 2).max(1));
            let bubble_w = bubble_w.min(w.saturating_sub(70)).max(40);
            let bx = if right_aligned { w.saturating_sub(bubble_w + 38) } else { 48 };
            let bubble_col = if right_aligned { [0xc8 + (hash % 24) as u8, 0xe8 - (hash % 20) as u8, 0xd4, 0xff] } else { [0xff, 0xfc - (hash % 12) as u8, 0xf8, 0xff] };

            // Avatar square with unique color pattern
            let ax = if right_aligned { w.saturating_sub(32) } else { 12 };
            let av_col = [(40 + (hash & 0x7f)) as u8, (50 + ((hash >> 8) & 0x7f)) as u8, (60 + ((hash >> 16) & 0x7f)) as u8, 0xff];
            fill_rect(&mut doc, ax, y + 4, 22, 22, av_col);
            fill_rect(&mut doc, ax + 5, y + 9, 12, 6, [0xff, 0xff, 0xff, 0xff]);

            // Bubble border + fill
            fill_rect(&mut doc, bx, y, bubble_w, card_h, [0xb8, 0xbc, 0xc2, 0xff]);
            fill_rect(&mut doc, bx + 1, y + 1, bubble_w.saturating_sub(2), card_h.saturating_sub(2), bubble_col);

            // Pseudo-text glyph lines inside bubble (non-periodic strokes)
            let mut ty = y + 8;
            let mut line = 0u32;
            while ty + 8 < y + card_h {
                let mut tx = bx + 8;
                let mut word = 0u32;
                let line_end = bx + bubble_w.saturating_sub(10);
                while tx + 6 < line_end {
                    let wh = hash.wrapping_add(line * 131).wrapping_add(word * 977).wrapping_mul(1103515245);
                    let gw = 4 + (wh % 11);
                    let gh = 4 + ((wh >> 5) % 5);
                    if tx + gw >= line_end {
                        break;
                    }
                    let ink = [
                        (20 + (wh & 0x3f)) as u8,
                        (24 + ((wh >> 6) & 0x3f)) as u8,
                        (30 + ((wh >> 12) & 0x3f)) as u8,
                        0xfe, // distinct alpha byte to verify BGRA preservation
                    ];
                    fill_rect(&mut doc, tx, ty + (wh % 2), gw, gh, ink);
                    tx += gw + 3 + ((wh >> 10) % 5);
                    word += 1;
                }
                ty += 12;
                line += 1;
            }

            y += card_h + 8 + ((hash >> 4) % 10);
            idx += 1;
        }
        doc
    }

    fn crop_rows(doc: &Pixels, y0: u32, h: u32) -> Pixels {
        let stride = doc.w as usize * 4;
        let bgra = doc.bgra[y0 as usize * stride..(y0 + h) as usize * stride].to_vec();
        Pixels { w: doc.w, h, bgra }
    }

    fn compose_chrome_frame(doc: &Pixels, scroll_y: u32, view_h: u32, header: &Pixels, footer: &Pixels) -> Pixels {
        let w = doc.w;
        let stride = w as usize * 4;
        let h = header.h + view_h + footer.h;
        let mut bgra = Vec::with_capacity(h as usize * stride);
        bgra.extend_from_slice(&header.bgra);
        bgra.extend_from_slice(&doc.bgra[scroll_y as usize * stride..(scroll_y + view_h) as usize * stride]);
        bgra.extend_from_slice(&footer.bgra);
        Pixels { w, h, bgra }
    }

    fn make_header(w: u32, h: u32) -> Pixels {
        let mut img = make_solid(w, h, [0x2a, 0x26, 0x24, 0xff]);
        fill_rect(&mut img, 12, 10, w.saturating_sub(90), h.saturating_sub(22), [0x44, 0x40, 0x3d, 0xff]);
        fill_rect(&mut img, 20, 16, 48, 10, [0xd8, 0xd8, 0xd8, 0xff]);
        fill_rect(&mut img, 0, h - 2, w, 2, [0x60, 0x5c, 0x58, 0xff]);
        img
    }

    fn make_footer(w: u32, h: u32) -> Pixels {
        let mut img = make_solid(w, h, [0xea, 0xea, 0xec, 0xff]);
        fill_rect(&mut img, 0, 0, w, 2, [0xb0, 0xb2, 0xb8, 0xff]);
        fill_rect(&mut img, 14, 10, w.saturating_sub(80), h.saturating_sub(20), [0xff, 0xff, 0xff, 0xff]);
        fill_rect(&mut img, w.saturating_sub(56), 14, 42, h.saturating_sub(28), [0xd0, 0x7a, 0x28, 0xff]);
        img
    }

    fn draw_scrollbar(frame: &mut Pixels, top: u32, bottom: u32, thumb_y: u32, thumb_h: u32, bar_w: u32) {
        let x = frame.w.saturating_sub(bar_w);
        let track_h = frame.h.saturating_sub(top + bottom);
        fill_rect(frame, x, top, bar_w, track_h, [0xe4, 0xe4, 0xe4, 0xff]);
        fill_rect(frame, x + 3, top + thumb_y, bar_w.saturating_sub(6), thumb_h, [0x88, 0x88, 0x88, 0xff]);
    }

    #[test]
    fn basic_multi_frame_scroll_preserves_exact_bgra() {
        let doc = make_synthetic_doc(320, 900);
        let mut s = Stitch::new(crop_rows(&doc, 0, 260));
        assert_eq!(s.height(), 260);

        assert_eq!(s.push(crop_rows(&doc, 60, 260)), Ok(60));
        assert_eq!(s.height(), 320);

        assert_eq!(s.push(crop_rows(&doc, 175, 260)), Ok(115));
        assert_eq!(s.height(), 435);

        assert_eq!(s.push(crop_rows(&doc, 218, 260)), Ok(43));
        assert_eq!(s.height(), 478);

        let out = s.finish();
        let expected = crop_rows(&doc, 0, 478);
        assert_eq!(out.w, expected.w);
        assert_eq!(out.h, expected.h);
        assert_eq!(out.bgra, expected.bgra);
    }

    #[test]
    fn unchanged_frame_returns_zero_without_appending() {
        let doc = make_synthetic_doc(320, 600);
        let f0 = crop_rows(&doc, 0, 240);
        let mut s = Stitch::new(f0.clone());

        assert_eq!(s.push(f0.clone()), Ok(0));
        assert_eq!(s.height(), 240);

        assert_eq!(s.push(crop_rows(&doc, 72, 240)), Ok(72));
        assert_eq!(s.height(), 312);
        assert_eq!(s.push(crop_rows(&doc, 72, 240)), Ok(0));
        assert_eq!(s.height(), 312);

        let out = s.finish();
        assert_eq!(out.bgra, crop_rows(&doc, 0, 312).bgra);
    }

    #[test]
    fn sticky_header_and_footer_no_duplication() {
        let doc = make_synthetic_doc(360, 900);
        let header = make_header(360, 44);
        let footer = make_footer(360, 56);
        let view_h = 220;

        let f0 = compose_chrome_frame(&doc, 0, view_h, &header, &footer);
        let f1 = compose_chrome_frame(&doc, 70, view_h, &header, &footer);
        let f2 = compose_chrome_frame(&doc, 165, view_h, &header, &footer);

        let mut s = Stitch::new(f0);
        assert_eq!(s.push(f1), Ok(70));
        assert_eq!(s.push(f2), Ok(95));
        assert_eq!(s.height(), 44 + 220 + 70 + 95 + 56);

        let out = s.finish();
        let expected = compose_chrome_frame(&doc, 0, view_h + 165, &header, &footer);
        assert_eq!(out.bgra, expected.bgra);
    }

    #[test]
    fn sticky_chrome_with_blinking_caret_and_clock() {
        let doc = make_synthetic_doc(400, 900);
        let header0 = make_header(400, 46);
        let mut header1 = header0.clone();
        // Small clock digit update on top toolbar
        fill_rect(&mut header1, 340, 14, 16, 12, [0xff, 0xff, 0xee, 0xff]);

        let footer0 = make_footer(400, 60);
        let mut footer1 = footer0.clone();
        // Blinking 2px text caret inside chat input box
        fill_rect(&mut footer1, 24, 18, 2, 20, [0x10, 0x10, 0x10, 0xff]);

        let view_h = 240;
        let f0 = compose_chrome_frame(&doc, 0, view_h, &header0, &footer0);
        let f1 = compose_chrome_frame(&doc, 80, view_h, &header1, &footer1);
        let f2 = compose_chrome_frame(&doc, 150, view_h, &header0, &footer0);

        let mut s = Stitch::new(f0);
        assert_eq!(s.push(f1), Ok(80));
        assert_eq!(s.push(f2), Ok(70));
        assert_eq!(s.height(), 46 + view_h + 150 + 60);

        let out = s.finish();
        let expected = compose_chrome_frame(&doc, 0, view_h + 150, &header0, &footer0);
        assert_eq!(out.bgra, expected.bgra);
    }

    #[test]
    fn right_side_scrollbar_moving_down_while_content_scrolls_up() {
        let doc = make_synthetic_doc(360, 800);
        let header = make_header(360, 40);
        let footer = make_footer(360, 48);
        let view_h = 240;

        let mut f0 = compose_chrome_frame(&doc, 0, view_h, &header, &footer);
        let mut f1 = compose_chrome_frame(&doc, 84, view_h, &header, &footer);
        let mut f2 = compose_chrome_frame(&doc, 170, view_h, &header, &footer);

        draw_scrollbar(&mut f0, 40, 48, 8, 50, 18);
        draw_scrollbar(&mut f1, 40, 48, 56, 50, 18);
        draw_scrollbar(&mut f2, 40, 48, 112, 50, 18);

        let mut s = Stitch::new(f0);
        assert_eq!(s.push(f1), Ok(84));
        assert_eq!(s.push(f2), Ok(86));
        assert_eq!(s.height(), 40 + view_h + 170 + 48);
    }

    #[test]
    fn small_dynamic_widget_no_scroll_and_with_scroll() {
        let doc = make_synthetic_doc(400, 900);
        let f0 = crop_rows(&doc, 0, 300);
        let mut f0_anim = f0.clone();
        // 36x36 animated spinner in the middle, no scroll
        fill_rect(&mut f0_anim, 180, 130, 36, 36, [0x20, 0x30, 0xf0, 0xff]);

        let mut s = Stitch::new(f0);
        assert_eq!(s.push(f0_anim), Ok(0));
        assert_eq!(s.height(), 300);

        // Now scroll by 90px while the 36x36 widget also animates
        let mut f1 = crop_rows(&doc, 90, 300);
        fill_rect(&mut f1, 180, 90, 36, 36, [0x10, 0xe0, 0x40, 0xff]);
        assert_eq!(s.push(f1), Ok(90));
        assert_eq!(s.height(), 390);
    }

    #[test]
    fn sparse_chat_messages_stitch_accurately() {
        let mut doc = make_solid(420, 700, [0xff, 0xff, 0xff, 0xff]);
        // Sparse small chat messages scattered vertically
        for (i, &y) in [24u32, 92, 168, 250, 336, 420, 510, 600].iter().enumerate() {
            let x = if i % 2 == 0 { 24 } else { 270 };
            let bw = 72 + ((i as u32 * 19) % 45);
            fill_rect(&mut doc, x, y, bw, 22, [0xe6, 0xec, 0xf4, 0xff]);
            for k in 0..5u32 {
                let gx = x + 6 + k * 11;
                if gx + 7 < x + bw {
                    let c = [20 + (i as u8 * 17), 30 + (k as u8 * 21), 40, 0xff];
                    fill_rect(&mut doc, gx, y + 6 + ((i as u32 + k) % 3), 7, 8, c);
                }
            }
        }

        let mut s = Stitch::new(crop_rows(&doc, 0, 280));
        assert_eq!(s.push(crop_rows(&doc, 80, 280)), Ok(80));
        assert_eq!(s.push(crop_rows(&doc, 176, 280)), Ok(96));
        let out = s.finish();
        assert_eq!(out.bgra, crop_rows(&doc, 0, 456).bgra);
    }

    #[test]
    fn reject_blank_vertical_stripes_and_smooth_gradient() {
        // Identical blank -> Ok(0); different solid -> Err
        let white = make_solid(200, 200, [0xff, 0xff, 0xff, 0xff]);
        let gray = make_solid(200, 200, [0xc0, 0xc0, 0xc0, 0xff]);
        let mut s = Stitch::new(white.clone());
        assert_eq!(s.push(white), Ok(0));
        assert!(s.push(gray).is_err());
        assert_eq!(s.height(), 200);

        // Vertical stripes (no vertical variation)
        let mut v1 = make_solid(200, 200, [0xff, 0xff, 0xff, 0xff]);
        let mut v2 = make_solid(200, 200, [0xff, 0xff, 0xff, 0xff]);
        for x in (0..200u32).step_by(8) {
            fill_rect(&mut v1, x, 0, 4, 200, [0x20, 0x20, 0x20, 0xff]);
            fill_rect(&mut v2, x + 2, 0, 4, 200, [0x20, 0x20, 0x20, 0xff]);
        }
        let mut sv = Stitch::new(v1);
        assert!(sv.push(v2).is_err());
        assert_eq!(sv.height(), 200);

        // Smooth vertical gradient (low vertical contrast per row)
        let mut grad = make_solid(200, 400, [0, 0, 0, 0xff]);
        for y in 0..400u32 {
            let v = (y * 200 / 400) as u8;
            fill_rect(&mut grad, 0, y, 200, 1, [v, v, v, 0xff]);
        }
        let mut sg = Stitch::new(crop_rows(&grad, 0, 200));
        assert!(sg.push(crop_rows(&grad, 40, 200)).is_err());
        assert_eq!(sg.height(), 200);
    }

    #[test]
    fn reject_repeating_periodic_textures() {
        // Horizontal stripes period 20px, shifted by 10px
        let mut stripes = make_solid(240, 400, [0xff, 0xff, 0xff, 0xff]);
        for y in (0..400u32).step_by(20) {
            fill_rect(&mut stripes, 0, y, 240, 10, [0x30, 0x40, 0x50, 0xff]);
        }
        let mut s1 = Stitch::new(crop_rows(&stripes, 0, 240));
        assert!(s1.push(crop_rows(&stripes, 10, 240)).is_err());
        assert_eq!(s1.height(), 240);

        // Fine period-2 alternating rows, shifted by 1px
        let mut fine = make_solid(200, 300, [0xff, 0xff, 0xff, 0xff]);
        for y in (0..300u32).step_by(2) {
            fill_rect(&mut fine, 0, y, 200, 1, [0x20, 0x20, 0x20, 0xff]);
        }
        let mut s2 = Stitch::new(crop_rows(&fine, 0, 200));
        assert!(s2.push(crop_rows(&fine, 1, 200)).is_err());
        assert_eq!(s2.height(), 200);

        // Identical repeated list rows (period 40px, shifted by 20px)
        let mut rows = make_solid(260, 400, [0xfa, 0xfa, 0xfa, 0xff]);
        for y in (0..400u32).step_by(40) {
            fill_rect(&mut rows, 16, y + 6, 20, 20, [0x40, 0x80, 0xc0, 0xff]);
            fill_rect(&mut rows, 48, y + 10, 120, 6, [0x30, 0x30, 0x30, 0xff]);
            fill_rect(&mut rows, 48, y + 22, 80, 5, [0x60, 0x60, 0x60, 0xff]);
            fill_rect(&mut rows, 0, y + 39, 260, 1, [0xd0, 0xd0, 0xd0, 0xff]);
        }
        let mut s3 = Stitch::new(crop_rows(&rows, 0, 240));
        assert!(s3.push(crop_rows(&rows, 20, 240)).is_err());
        assert_eq!(s3.height(), 240);
    }

    #[test]
    fn reject_unrelated_and_upward_scroll_while_preserving_state() {
        let doc1 = make_synthetic_doc(300, 700);
        let mut doc2 = make_solid(300, 300, [0x12, 0x18, 0x22, 0xff]);
        for y in (10..280u32).step_by(27) {
            fill_rect(&mut doc2, 20 + (y % 70), y, 110, 14, [0xdd, 0x99, 0x44, 0xff]);
        }

        let mut s = Stitch::new(crop_rows(&doc1, 100, 260));
        assert_eq!(s.push(crop_rows(&doc1, 170, 260)), Ok(70));
        assert_eq!(s.height(), 330);

        // Unrelated frame fails and keeps old state
        assert!(s.push(doc2).is_err());
        assert_eq!(s.height(), 330);

        // Upward scroll (back to y=120) fails and keeps old state
        assert!(s.push(crop_rows(&doc1, 120, 260)).is_err());
        assert_eq!(s.height(), 330);

        // Subsequent valid downward scroll still succeeds seamlessly
        assert_eq!(s.push(crop_rows(&doc1, 240, 260)), Ok(70));
        assert_eq!(s.height(), 400);
        assert_eq!(s.finish().bgra, crop_rows(&doc1, 100, 400).bgra);
    }

    #[test]
    fn tiny_and_large_scroll_jumps() {
        let doc = make_synthetic_doc(320, 900);
        let mut s = Stitch::new(crop_rows(&doc, 0, 280));

        // Tiny trackpad nudges
        assert_eq!(s.push(crop_rows(&doc, 2, 280)), Ok(2));
        assert_eq!(s.push(crop_rows(&doc, 5, 280)), Ok(3));

        // Large ~78% viewport jump (220 out of 280px)
        assert_eq!(s.push(crop_rows(&doc, 225, 280)), Ok(220));
        assert_eq!(s.height(), 505);
        assert_eq!(s.finish().bgra, crop_rows(&doc, 0, 505).bgra);
    }

    #[test]
    fn enforces_limits_and_invalid_inputs_preserving_state() {
        // Exact limit boundaries
        assert!(checked_output_bytes(4096, 8192).is_ok()); // 128 MiB exactly
        assert!(checked_output_bytes(4096, 8193).is_err()); // > 128 MiB
        assert!(checked_output_bytes(64, MAX_DIM).is_ok());
        assert!(checked_output_bytes(64, MAX_DIM + 1).is_err());
        assert!(checked_output_bytes(MAX_DIM + 1, 64).is_err());

        // Width mismatch & corrupted buffer length preserve state
        let doc = make_synthetic_doc(200, 500);
        let mut s = Stitch::new(crop_rows(&doc, 0, 200));
        assert!(s.push(make_solid(180, 200, [0; 4])).is_err());
        assert!(s.push(Pixels { w: 200, h: 200, bgra: vec![0; 10] }).is_err());
        assert_eq!(s.height(), 200);

        // Invalid initial frame never panics and rejects push
        let bad = Pixels { w: 0, h: 0, bgra: Vec::new() };
        let mut sb = Stitch::new(bad);
        assert_eq!(sb.height(), 0);
        assert!(sb.push(crop_rows(&doc, 0, 200)).is_err());
        assert_eq!(sb.finish().w, 0);

        // Exceeding MAX_DIM on push rejects and preserves old state
        let tall = make_synthetic_doc(64, 16_384);
        let mut st = Stitch::new(crop_rows(&tall, 0, 16_340));
        assert_eq!(st.height(), 16_340);
        // Would require 16_340 + 44 = 16_384 (fits)
        assert_eq!(st.push(crop_rows(&tall, 44, 16_340)), Ok(44));
        assert_eq!(st.height(), 16_384);
        // Unchanged at exact limit still returns Ok(0)
        assert_eq!(st.push(crop_rows(&tall, 44, 16_340)), Ok(0));
        // Any further growth exceeds MAX_DIM -> Err & preserves height 16_384
        let mut extra_doc = make_synthetic_doc(64, 16_450);
        // Copy tail so overlap matches genuinely
        let stride = 64 * 4;
        extra_doc.bgra[..16_384 * stride].copy_from_slice(&tall.bgra);
        assert!(st.push(crop_rows(&extra_doc, 100, 16_340)).is_err());
        assert_eq!(st.height(), 16_384);
    }

    #[test]
    fn large_hd_frame_stitches_accurately_with_chrome_and_scrollbar() {
        let doc = make_synthetic_doc(1280, 1400);
        let header = make_header(1280, 72);
        let footer = make_footer(1280, 96);
        let view_h = 552; // total frame = 1280x720

        let mut f0 = compose_chrome_frame(&doc, 0, view_h, &header, &footer);
        let mut f1 = compose_chrome_frame(&doc, 213, view_h, &header, &footer);
        draw_scrollbar(&mut f0, 72, 96, 12, 120, 20);
        draw_scrollbar(&mut f1, 72, 96, 140, 120, 20);

        let mut s = Stitch::new(f0);
        assert_eq!(s.push(f1), Ok(213));
        assert_eq!(s.height(), 720 + 213);
        let out = s.finish();
        assert_eq!(out.w, 1280);
        assert_eq!(out.h, 933);
        // Verify original pixel bytes in interior content region are untouched
        let check_y = 72 + 300;
        let stride = 1280 * 4;
        assert_eq!(&out.bgra[check_y * stride + 40 * 4..check_y * stride + 1200 * 4], &doc.bgra[300 * stride + 40 * 4..300 * stride + 1200 * 4]);
    }

    #[test]
    fn custom_pixel_bytes_are_not_altered() {
        let mut doc = make_synthetic_doc(240, 500);
        // Stamp arbitrary non-premultiplied / unusual BGRA byte sequences into interior rows
        for y in 0..500u32 {
            let x = 20 + ((y * 7) % 160);
            set_px(&mut doc, x, y, [(y & 0xff) as u8, ((y * 3) & 0xff) as u8, 0xab, 0x37]);
        }
        let mut s = Stitch::new(crop_rows(&doc, 0, 220));
        assert_eq!(s.push(crop_rows(&doc, 64, 220)), Ok(64));
        let out = s.finish();
        assert_eq!(out.bgra, crop_rows(&doc, 0, 284).bgra);
    }

    #[test]
    fn odd_remainder_viewport_subpixel_jitter_and_1px_scroll() {
        // Viewport height 555 => ds = 2 or 4 with non-zero remainder; test odd scroll + minor AA jitter.
        let doc = make_synthetic_doc(480, 1200);
        let header = make_header(480, 37);
        let footer = make_footer(480, 43);
        let view_h = 555;

        let f0 = compose_chrome_frame(&doc, 0, view_h, &header, &footer);
        let mut f1 = compose_chrome_frame(&doc, 205, view_h, &header, &footer);
        // Inject minor +-3 per-channel subpixel jitter across scrolling area
        for y in 37..(37 + view_h) {
            let row = y as usize * 480 * 4;
            for x in (0..480usize).step_by(3) {
                let o = row + x * 4;
                f1.bgra[o] = f1.bgra[o].saturating_add(3);
                f1.bgra[o + 1] = f1.bgra[o + 1].saturating_sub(2);
                f1.bgra[o + 2] = f1.bgra[o + 2].saturating_add(2);
            }
        }
        let mut s = Stitch::new(f0);
        assert_eq!(s.push(f1), Ok(205));
        assert_eq!(s.height(), 37 + view_h + 205 + 43);

        // 1px scroll nudge on crisp content
        let mut s1 = Stitch::new(crop_rows(&doc, 0, 260));
        assert_eq!(s1.push(crop_rows(&doc, 1, 260)), Ok(1));
        assert_eq!(s1.finish().bgra, crop_rows(&doc, 0, 261).bgra);
    }

    #[test]
    fn varying_frame_heights_stitch_cleanly() {
        let doc = make_synthetic_doc(320, 700);
        let mut s = Stitch::new(crop_rows(&doc, 0, 300));
        assert_eq!(s.push(crop_rows(&doc, 140, 220)), Ok(60));
        assert_eq!(s.height(), 360);
        assert_eq!(s.finish().bgra, crop_rows(&doc, 0, 360).bgra);
    }

    #[test]
    fn regular_tile_edges_do_not_fall_between_all_sample_rows() {
        let mut doc = make_solid(192, 610, [40, 27, 22, 255]);
        for y in (0..610u32).step_by(13) {
            for x in (0..192u32).step_by(22) {
                let [b, g, r, _] = (x + y * 192).wrapping_mul(2654435761).to_le_bytes();
                fill_rect(&mut doc, x, y, 21, 12, [b, g, r, 255]);
            }
        }
        for delta in [10, 12, 31, 113, 114, 116, 165, 166] {
            let mut s = Stitch::new(crop_rows(&doc, 303 % 13, 320));
            assert_eq!(s.push_auto(crop_rows(&doc, 303 % 13 + delta, 320)), Ok(delta), "step {delta}");
            assert_eq!(s.finish().bgra, crop_rows(&doc, 303 % 13, 320 + delta).bgra);
        }
    }

    #[test]
    fn auto_push_stitches_deduplicates_micro_nudge_and_flags_upward_without_pollution() {
        let doc = make_synthetic_doc(340, 900);
        let header = make_header(340, 40);
        let footer = make_footer(340, 48);
        let view_h = 220;

        let mut s = Stitch::new(compose_chrome_frame(&doc, 100, view_h, &header, &footer));
        // Micro 2px nudge is treated as unchanged in auto mode to avoid bounce spam.
        assert_eq!(s.push_auto(compose_chrome_frame(&doc, 102, view_h, &header, &footer)), Ok(0));
        assert_eq!(s.height(), 40 + view_h + 48);

        // Natural downward scroll stitches accurately.
        assert_eq!(s.push_auto(compose_chrome_frame(&doc, 180, view_h, &header, &footer)), Ok(80));
        assert_eq!(s.height(), 40 + view_h + 80 + 48);

        // Duplicate settled frame deduplicates to 0.
        assert_eq!(s.push_auto(compose_chrome_frame(&doc, 180, view_h, &header, &footer)), Ok(0));
        assert_eq!(s.height(), 40 + view_h + 80 + 48);

        // Upward scroll is explicitly detected and does not pollute state.
        assert_eq!(s.push_auto(compose_chrome_frame(&doc, 120, view_h, &header, &footer)), Err("scrolled upward"));
        assert_eq!(s.height(), 40 + view_h + 80 + 48);

        // Resuming downward scroll past previous tail stitches cleanly.
        assert_eq!(s.push_auto(compose_chrome_frame(&doc, 260, view_h, &header, &footer)), Ok(80));
        assert_eq!(s.finish().bgra, compose_chrome_frame(&doc, 100, view_h + 160, &header, &footer).bgra);
    }

    #[test]
    fn undo_restores_exact_pixels_and_allows_clean_re_stitch() {
        let doc = make_synthetic_doc(320, 900);
        let header = make_header(320, 36);
        let footer = make_footer(320, 44);
        let view_h = 220;

        let f0 = compose_chrome_frame(&doc, 0, view_h, &header, &footer);
        let f1 = compose_chrome_frame(&doc, 72, view_h, &header, &footer);
        let f2 = compose_chrome_frame(&doc, 150, view_h, &header, &footer);

        let mut s = Stitch::new(f0.clone());
        assert_eq!(s.undo(), None);

        assert_eq!(s.push_auto(f1), Ok(72));
        assert_eq!(s.push_auto(f2), Ok(78));
        assert_eq!(s.height(), 36 + view_h + 150 + 44);

        assert_eq!(s.undo(), Some(78));
        assert_eq!(s.height(), 36 + view_h + 72 + 44);

        // Re-stitching a different scroll offset from f1 succeeds cleanly.
        let f2_alt = compose_chrome_frame(&doc, 132, view_h, &header, &footer);
        assert_eq!(s.push_auto(f2_alt), Ok(60));
        assert_eq!(s.height(), 36 + view_h + 132 + 44);

        // Undoing back to initial frame restores exact initial bytes.
        assert_eq!(s.undo(), Some(60));
        assert_eq!(s.undo(), Some(72));
        assert_eq!(s.undo(), None);
        assert_eq!(s.finish().bgra, f0.bgra);
    }

    #[test]
    fn thumbnail_anchors_to_bottom_tail_and_preserves_short_aspect() {
        // Tall canvas: top half red, bottom half blue -> bottom-anchored thumbnail must reflect bottom tail.
        let mut tall = make_solid(200, 600, [0x10, 0x10, 0xe0, 0xff]);
        fill_rect(&mut tall, 0, 400, 200, 200, [0xe0, 0x20, 0x10, 0xff]);
        let t = thumbnail(&tall, 48, 36);
        assert_eq!((t.w, t.h), (48, 36));
        assert_eq!(t.bgra.len(), 48 * 36 * 4);
        assert_eq!(&t.bgra[..4], &[0xe0, 0x20, 0x10, 0xff]);

        // Wide short strip preserves aspect ratio without vertical stretching.
        let wide = make_solid(400, 100, [0x40, 0x80, 0xc0, 0xff]);
        let tw = thumbnail(&wide, 48, 36);
        assert_eq!(tw.w, 48);
        assert_eq!(tw.h, 12);
        assert_eq!(tw.bgra.len(), 48 * 12 * 4);
        assert_eq!(&tw.bgra[..4], &[0x40, 0x80, 0xc0, 0xff]);
    }
}
