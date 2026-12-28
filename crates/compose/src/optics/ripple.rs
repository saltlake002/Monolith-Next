//! Pure optical background-pixel refraction ripples with physical Cauchy chromatic dispersion.
//!
//! Zero painted rainbow overlays: every chromatic fringe comes strictly from splitting real
//! desktop background pixels across 5 spectral wavelengths (n_R < n_G < n_B) along the curved
//! liquid wave slope, finished with subtle achromatic Fresnel glass specular & caustic light.
use super::{round_box_normal_2d, sdf_round_box_exact, smooth, OutputBounds};
use crate::gfx::{Gfx, Layer};
use smooth_shapes::color::Color;
use smooth_shapes::{rect, Rect};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::Graphics::Gdi::*;
use windows::UI::Composition::ContainerVisual;
use windows_numerics::{Vector2, Vector3};

const FRAME_INTERVAL: Duration = Duration::from_millis(16);
const MAX_BUF_W: u32 = 540;
const MAX_BUF_H: u32 = 180;

/// Background patch captured once in BGRA (`w * h * 4`) matching the ripple simulation buffer.
pub struct BackdropPatch {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

/// Monitor geometry and capture permission shared by ripple triggers.
#[derive(Clone, Copy)]
pub struct Screen {
    pub output: OutputBounds,
    pub size_dip: (f32, f32),
    pub scale: f32,
    pub capture: bool,
}

enum Mode {
    EdgeWake { origin_x: f32, started: Instant, duration: Duration },
    EdgeDwell { center_x: f32, pill_w: f32, started: Instant, duration: Duration },
    DwellRelax { center_x: f32, pill_w: f32, peak_p: f32, started: Instant, duration: Duration },
    DwellBurst { center_x: f32, pill_w: f32, started: Instant, duration: Duration },
    PillLand { pill_local: Rect, radius: f32, started: Instant, duration: Duration },
}

struct Active {
    patch_dip: Rect,
    scale: f32,
    buf_w: u32,
    buf_h: u32,
    bg: Option<BackdropPatch>,
    out: Vec<u8>,
    mode: Mode,
    last_paint: Option<Instant>,
}

/// One reusable compositor layer driving a single pure-optical refraction ripple.
pub struct Ripple {
    layer: Layer,
    active: Option<Active>,
}

impl Ripple {
    pub fn new(gfx: &Rc<Gfx>, parent: &ContainerVisual, _accent: Color) -> Result<Self> {
        let layer = gfx.layer()?;
        layer.visual.SetIsVisible(false)?;
        parent.Children()?.InsertAtTop(&layer.visual)?;
        Ok(Self { layer, active: None })
    }

    pub fn recolor(&mut self, _accent: Color) {}

    pub fn dwelling(&self) -> bool {
        matches!(self.active.as_ref().map(|a| &a.mode), Some(Mode::EdgeDwell { .. }))
    }

    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    pub fn clear(&mut self) {
        if self.active.take().is_some() {
            let _ = self.layer.visual.SetIsVisible(false);
        }
    }

    /// One-shot top-edge liquid refraction ripple when waking a hidden island.
    pub fn edge_wake(&mut self, screen: Screen, x_dip: f32, duration: Duration) {
        if duration.is_zero() {
            self.clear();
            return;
        }
        let patch = clamp_patch(rect(x_dip - 220.0, 0.0, 440.0, 124.0), screen.size_dip);
        self.start(screen, patch, Mode::EdgeWake { origin_x: x_dip - patch.x, started: Instant::now(), duration });
    }

    /// Start the 190ms top-center liquid meniscus refraction cue before Control Center opens.
    pub fn edge_dwell(&mut self, screen: Screen, center_x: f32, pill_w: f32, duration: Duration) {
        if duration.is_zero() {
            self.clear();
            return;
        }
        let w = (pill_w + 180.0).clamp(360.0, 480.0);
        let patch = clamp_patch(rect(center_x - w * 0.5, 0.0, w, 114.0), screen.size_dip);
        self.start(screen, patch, Mode::EdgeDwell { center_x: center_x - patch.x, pill_w, started: Instant::now(), duration });
    }

    /// Release an active dwell meniscus into an outward surface-tension refraction ripple.
    pub fn edge_dwell_release(&mut self, duration: Duration) {
        let Some(act) = self.active.as_mut() else { return };
        let Mode::EdgeDwell { center_x, pill_w, .. } = act.mode else { return };
        if duration.is_zero() {
            self.clear();
            return;
        }
        let now = Instant::now();
        act.mode = Mode::DwellBurst { center_x, pill_w, started: now, duration };
        act.last_paint = None;
        let _ = self.paint_now(now);
    }

    /// Smoothly relax an active dwell meniscus without disturbing a wake or release ripple.
    pub fn edge_dwell_cancel(&mut self, duration: Duration) {
        let Some(act) = self.active.as_mut() else { return };
        let Mode::EdgeDwell { center_x, pill_w, started, duration: dwell_dur } = act.mode else { return };
        if duration.is_zero() {
            self.clear();
            return;
        }
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        let peak_p = (elapsed / dwell_dur.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        if peak_p <= 0.02 {
            self.clear();
            return;
        }
        act.mode = Mode::DwellRelax { center_x, pill_w, peak_p, started: now, duration };
        act.last_paint = None;
        let _ = self.paint_now(now);
    }

    /// Capsule-conformal micro refraction ripple when a screenshot lands in the pill.
    pub fn pill_land(&mut self, screen: Screen, pill_dip: Rect, radius_dip: f32, duration: Duration) {
        if duration.is_zero() || pill_dip.w < 4.0 || pill_dip.h < 4.0 {
            self.clear();
            return;
        }
        const MARGIN: f32 = 60.0;
        let raw = rect(pill_dip.x - MARGIN, (pill_dip.y - MARGIN).max(0.0), pill_dip.w + MARGIN * 2.0, pill_dip.h + MARGIN * 2.0);
        let patch = clamp_patch(raw, screen.size_dip);
        let pill_local = pill_dip.offset(-patch.x, -patch.y);
        self.start(screen, patch, Mode::PillLand { pill_local, radius: radius_dip, started: Instant::now(), duration });
    }

    fn start(&mut self, screen: Screen, patch_dip: Rect, mode: Mode) {
        if patch_dip.w < 4.0 || patch_dip.h < 4.0 {
            self.clear();
            return;
        }
        let (buf_w, buf_h) = sim_size(patch_dip, screen.scale);
        let bg = screen.capture.then(|| capture_backdrop(screen.output, patch_dip, screen.scale, buf_w, buf_h)).flatten();
        let out = vec![0u8; (buf_w * buf_h * 4) as usize];
        self.active = Some(Active { patch_dip, scale: screen.scale, buf_w, buf_h, bg, out, mode, last_paint: None });
        let _ = self.paint_now(Instant::now());
    }

    /// Advance the active ripple at ~60 fps. Returns the next wake deadline while animating.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let act = self.active.as_ref()?;
        if act.finished(now) {
            self.clear();
            return None;
        }
        if let Some(last) = act.last_paint {
            let next = last + FRAME_INTERVAL;
            if now < next {
                return Some(next);
            }
        }
        if self.paint_now(now).is_err() {
            self.clear();
            return None;
        }
        self.active.as_ref().map(|_| now + FRAME_INTERVAL)
    }

    fn paint_now(&mut self, now: Instant) -> Result<()> {
        let Some(act) = self.active.as_mut() else { return Ok(()) };
        if act.finished(now) {
            self.clear();
            return Ok(());
        }
        render_active(act, now);
        act.last_paint = Some(now);
        let (bw, bh) = (act.buf_w, act.buf_h);
        let px = &act.out;
        let mut uploaded = false;
        self.layer.paint(bw as f32, bh as f32, 1.0, |p| {
            uploaded = p.draw_bgra(bw, bh, px);
        })?;
        if !uploaded {
            self.clear();
            return Ok(());
        }
        self.layer.stretch()?;
        let r = act.patch_dip;
        let k = act.scale;
        self.layer.visual.SetOffset(Vector3 { X: (r.x * k).round(), Y: (r.y * k).round(), Z: 0.0 })?;
        self.layer.visual.SetSize(Vector2 { X: (r.w * k).round().max(1.0), Y: (r.h * k).round().max(1.0) })?;
        self.layer.visual.SetIsVisible(true)
    }
}

/// Manages independent top-edge and pill-landing refraction ripples on one monitor overlay.
pub struct RippleStage {
    pub edge: Ripple,
    pub land: Ripple,
}

impl RippleStage {
    pub fn new(gfx: &Rc<Gfx>, parent: &ContainerVisual, accent: Color) -> Result<Self> {
        let edge = Ripple::new(gfx, parent, accent)?;
        let land = Ripple::new(gfx, parent, accent)?;
        Ok(Self { edge, land })
    }

    pub fn recolor(&mut self, accent: Color) {
        self.edge.recolor(accent);
        self.land.recolor(accent);
    }

    pub fn clear(&mut self) {
        self.edge.clear();
        self.land.clear();
    }

    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let a = self.edge.tick(now);
        let b = self.land.tick(now);
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, y) => x.or(y),
        }
    }
}

impl Active {
    fn finished(&self, now: Instant) -> bool {
        match self.mode {
            Mode::EdgeWake { started, duration, .. } | Mode::DwellRelax { started, duration, .. } | Mode::DwellBurst { started, duration, .. } | Mode::PillLand { started, duration, .. } => {
                now.saturating_duration_since(started) >= duration
            }
            Mode::EdgeDwell { started, duration, .. } => now.saturating_duration_since(started) >= duration + Duration::from_secs(2),
        }
    }
}

fn clamp_patch(r: Rect, overlay: (f32, f32)) -> Rect {
    let x0 = r.x.max(0.0).floor();
    let y0 = r.y.max(0.0).floor();
    let x1 = r.right().min(overlay.0).ceil();
    let y1 = r.bottom().min(overlay.1).ceil();
    rect(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

fn sim_size(patch_dip: Rect, scale: f32) -> (u32, u32) {
    let target_w = (patch_dip.w * scale.clamp(1.0, 1.35)).round().max(2.0);
    let target_h = (patch_dip.h * scale.clamp(1.0, 1.35)).round().max(2.0);
    let fit = (MAX_BUF_W as f32 / target_w).min(MAX_BUF_H as f32 / target_h).min(1.0);
    ((target_w * fit).round().clamp(2.0, MAX_BUF_W as f32) as u32, (target_h * fit).round().clamp(2.0, MAX_BUF_H as f32) as u32)
}

fn capture_backdrop(output: OutputBounds, patch_dip: Rect, scale: f32, buf_w: u32, buf_h: u32) -> Option<BackdropPatch> {
    let px_x = (patch_dip.x * scale).round() as i32;
    let px_y = (patch_dip.y * scale).round() as i32;
    let px_w = (patch_dip.w * scale).round().max(1.0) as i32;
    let px_h = (patch_dip.h * scale).round().max(1.0) as i32;

    let src_l = (output.left + px_x).max(output.left);
    let src_t = (output.top + px_y).max(output.top);
    let src_r = (output.left + px_x + px_w).min(output.left + output.width);
    let src_b = (output.top + px_y + px_h).min(output.top + output.height);
    let cw = src_r - src_l;
    let ch = src_b - src_t;
    if cw <= 0 || ch <= 0 || cw > 4096 || ch > 2048 {
        return None;
    }

    let raw = bitblt_bgra(src_l, src_t, cw, ch)?;
    let bgra = if cw as u32 == buf_w && ch as u32 == buf_h { raw } else { resample_bgra(&raw, cw as u32, ch as u32, buf_w, buf_h) };
    Some(BackdropPatch { w: buf_w, h: buf_h, bgra })
}

fn bitblt_bgra(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    let info =
        BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
    unsafe {
        let mut ptr = std::ptr::null_mut();
        let dib = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut ptr, None, 0).ok()?;
        let src = GetDC(None);
        if src.is_invalid() {
            let _ = DeleteObject(dib.into());
            return None;
        }
        let dc = CreateCompatibleDC(Some(src));
        if dc.is_invalid() || ptr.is_null() {
            ReleaseDC(None, src);
            let _ = DeleteObject(dib.into());
            return None;
        }
        let old = SelectObject(dc, dib.into());
        let ok = !old.is_invalid() && BitBlt(dc, 0, 0, w, h, Some(src), x, y, SRCCOPY).is_ok() && GdiFlush().as_bool();
        ReleaseDC(None, src);
        let out = if ok { Some(std::slice::from_raw_parts(ptr.cast::<u8>(), (w * h * 4) as usize).to_vec()) } else { None };
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(dib.into());
        out
    }
}

fn resample_bgra(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    let sx_scale = sw as f32 / dw.max(1) as f32;
    let sy_scale = sh as f32 / dh.max(1) as f32;
    let max_x = sw.saturating_sub(1) as i32;
    let max_y = sh.saturating_sub(1) as i32;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_y as f32);
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_x as f32);
            let (b, g, r) = sample_rgb_bilinear(src, sw as usize, max_x, max_y, fx, fy);
            let i = ((y * dw + x) * 4) as usize;
            out[i] = b.round().clamp(0.0, 255.0) as u8;
            out[i + 1] = g.round().clamp(0.0, 255.0) as u8;
            out[i + 2] = r.round().clamp(0.0, 255.0) as u8;
            out[i + 3] = 255;
        }
    }
    out
}

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

#[inline]
fn sample_channel(bg: &[u8], stride: usize, max_x: i32, max_y: i32, fx: f32, fy: f32, ch: usize) -> f32 {
    let x0 = (fx.floor() as i32).clamp(0, max_x);
    let y0 = (fy.floor() as i32).clamp(0, max_y);
    let x1 = (x0 + 1).min(max_x);
    let y1 = (y0 + 1).min(max_y);
    let tx = (fx - x0 as f32).clamp(0.0, 1.0);
    let ty = (fy - y0 as f32).clamp(0.0, 1.0);
    let r0 = y0 as usize * stride;
    let r1 = y1 as usize * stride;
    let c00 = bg[(r0 + x0 as usize) * 4 + ch] as f32;
    let c10 = bg[(r0 + x1 as usize) * 4 + ch] as f32;
    let c01 = bg[(r1 + x0 as usize) * 4 + ch] as f32;
    let c11 = bg[(r1 + x1 as usize) * 4 + ch] as f32;
    let top = c00 + (c10 - c00) * tx;
    let bot = c01 + (c11 - c01) * tx;
    top + (bot - top) * ty
}

#[inline]
fn sample_rgb_bilinear(bg: &[u8], stride: usize, max_x: i32, max_y: i32, fx: f32, fy: f32) -> (f32, f32, f32) {
    (sample_channel(bg, stride, max_x, max_y, fx, fy, 0), sample_channel(bg, stride, max_x, max_y, fx, fy, 1), sample_channel(bg, stride, max_x, max_y, fx, fy, 2))
}

/// 5-band continuous Cauchy chromatic dispersion of real background pixels:
/// Blue bends furthest (`1 + spread`), Green follows Snell (`1.0`), Red bends least (`1 - spread`).
/// Weights per channel sum to exactly `1.0`, so flat backgrounds never get fake colors.
#[inline]
fn sample_cauchy(bg: &BackdropPatch, fx: f32, fy: f32, dx: f32, dy: f32, spread: f32) -> [f32; 3] {
    let stride = bg.w as usize;
    let max_x = bg.w.saturating_sub(1) as i32;
    let max_y = bg.h.saturating_sub(1) as i32;
    let cx = dx * spread;
    let cy = dy * spread;
    let hx = cx * 0.5;
    let hy = cy * 0.5;
    let bx = fx + dx;
    let by = fy + dy;

    let r = sample_channel(&bg.bgra, stride, max_x, max_y, bx - cx, by - cy, 2) * 0.58
        + sample_channel(&bg.bgra, stride, max_x, max_y, bx - hx, by - hy, 2) * 0.34
        + sample_channel(&bg.bgra, stride, max_x, max_y, bx, by, 2) * 0.08;
    let g = sample_channel(&bg.bgra, stride, max_x, max_y, bx - hx, by - hy, 1) * 0.20
        + sample_channel(&bg.bgra, stride, max_x, max_y, bx, by, 1) * 0.60
        + sample_channel(&bg.bgra, stride, max_x, max_y, bx + hx, by + hy, 1) * 0.20;
    let b = sample_channel(&bg.bgra, stride, max_x, max_y, bx, by, 0) * 0.08
        + sample_channel(&bg.bgra, stride, max_x, max_y, bx + hx, by + hy, 0) * 0.34
        + sample_channel(&bg.bgra, stride, max_x, max_y, bx + cx, by + cy, 0) * 0.58;
    [r * (1.0 / 255.0), g * (1.0 / 255.0), b * (1.0 / 255.0)]
}

#[inline]
fn pack_premul(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    let a = a.clamp(0.0, 1.0);
    let au = (a * 255.0).round() as u8;
    if au == 0 {
        return [0, 0, 0, 0];
    }
    let scale = a * 255.0;
    let q = |v: f32| (v.clamp(0.0, 1.0) * scale).round().clamp(0.0, au as f32) as u8;
    [q(b), q(g), q(r), au]
}

fn render_active(act: &mut Active, now: Instant) {
    let patch = act.patch_dip;
    let (bw, bh) = (act.buf_w, act.buf_h);
    let bg = act.bg.as_ref();
    let out = &mut act.out;
    match act.mode {
        Mode::EdgeWake { origin_x, started, duration } => {
            let t = (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            render_edge_wave(out, bg, patch, bw, bh, origin_x, 190.0, 80.0, t, 1.0);
        }
        Mode::EdgeDwell { center_x, pill_w, started, duration } => {
            let p = (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            render_edge_dwell(out, bg, patch, bw, bh, center_x, pill_w, p);
        }
        Mode::DwellRelax { center_x, pill_w, peak_p, started, duration } => {
            let t = (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            let p = peak_p * (1.0 - smooth(t));
            render_edge_dwell(out, bg, patch, bw, bh, center_x, pill_w, p);
        }
        Mode::DwellBurst { center_x, pill_w, started, duration } => {
            let t = (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            let rx = (pill_w * 0.56 + 110.0).min(patch.w * 0.48);
            render_edge_wave(out, bg, patch, bw, bh, center_x, rx, 76.0, t, 1.0);
        }
        Mode::PillLand { pill_local, radius, started, duration } => {
            let t = (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            render_pill_land(out, bg, patch, bw, bh, pill_local, radius, t);
        }
    }
}

/// Pure optical top-edge liquid wave: real Snell pixel bending + 5-band Cauchy dispersion
/// + subtle achromatic caustic focusing & razor-fine wet-glass specular glint.
#[allow(clippy::too_many_arguments)]
pub fn render_edge_wave(out: &mut [u8], bg: Option<&BackdropPatch>, patch: Rect, bw: u32, bh: u32, origin_x: f32, rx: f32, ry: f32, t: f32, intensity: f32) {
    let env = smooth(t / 0.08) * (1.0 - smooth((t - 0.14) / 0.86)).powf(1.3) * intensity;
    if env <= 0.001 {
        out.fill(0);
        return;
    }
    let e1 = ease_out_cubic(t);
    let r1 = 0.06 + 0.94 * e1;
    let sigma1 = 0.115;
    let t2 = ((t - 0.15) / 0.85).clamp(0.0, 1.0);
    let has_w2 = t > 0.15;
    let r2 = 0.04 + 0.80 * ease_out_cubic(t2);
    let sigma2 = 0.092;
    let env2 = if has_w2 { smooth(t2 / 0.14) * (1.0 - smooth((t2 - 0.14) / 0.86)) * 0.48 * intensity } else { 0.0 };

    let dip_per_x = patch.w / bw.max(1) as f32;
    let dip_per_y = patch.h / bh.max(1) as f32;
    let px_per_dip_x = bw as f32 / patch.w.max(1.0);
    let px_per_dip_y = bh as f32 / patch.h.max(1.0);
    let inv_rx = 1.0 / rx.max(1.0);
    let inv_ry = 1.0 / ry.max(1.0);
    let fil_half = 34.0 + rx * 0.88 * e1;
    let fil_env = smooth(t / 0.07) * (1.0 - smooth((t - 0.08) / 0.65)) * intensity;
    let feather = 16.0_f32;

    for y in 0..bh {
        let yd = (y as f32 + 0.5) * dip_per_y;
        let bot_fade = smooth((patch.h - yd) / feather);
        let uy = yd * inv_ry;
        let fy = y as f32;
        let row = y as usize * bw as usize;
        for x in 0..bw {
            let xd = (x as f32 + 0.5) * dip_per_x;
            let side_fade = smooth(xd / feather) * smooth((patch.w - xd) / feather);
            let mask = side_fade * bot_fade;
            if mask <= 0.002 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let dx_dip = xd - origin_x;
            let ux = dx_dip * inv_rx;
            let rho = ux.hypot(uy);

            // Physical wave height H, radial slope dH/dr (Snell deflection), and curvature d²H/dr² (caustics).
            let d1 = (rho - r1) / sigma1;
            let h1 = (-0.5 * d1 * d1).exp();
            let s1 = -d1 * h1;
            let curv1 = (1.0 - d1 * d1) * h1;
            let (h2, s2, curv2) = if has_w2 {
                let d2 = (rho - r2) / sigma2;
                let h = (-0.5 * d2 * d2).exp();
                (h * env2, -d2 * h * env2, (1.0 - d2 * d2) * h * env2)
            } else {
                (0.0, 0.0, 0.0)
            };

            let crest = (h1 * env + h2).min(1.15);
            let slope = s1 * env + s2;
            let curvature = curv1 * env + curv2 * 0.7;

            // Razor-thin colorless wet-glass meniscus glint right at y = 0..2.5 DIP.
            let fil_x = (-(dx_dip / fil_half.max(1.0)).powi(2) * 1.6).exp();
            let fil_y = (-yd * yd * 0.28).exp();
            let filament = fil_x * fil_y * fil_env * 0.42;

            let disp_mag = slope.abs();
            if crest < 0.006 && disp_mag < 0.006 && filament < 0.006 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            let inv_rho = 1.0 / rho.max(1e-4);
            let (nx, ny) = (ux * inv_rho, uy * inv_rho);

            // Directional studio-top Fresnel glint off the curved water wave face (pure colorless light).
            let light_dot = (-0.30 * nx - 0.95 * ny) * slope;
            let spec_glint = light_dot.max(0.0).powf(1.55) * 0.30 + filament * mask;
            let shade_lip = (-light_dot).max(0.0) * 0.16 * mask;

            let (fr, fg, fb, fa) = if let Some(b) = bg {
                // Ramp opacity to 1.0 before displacement becomes noticeable so sharp desktop text
                // bends cleanly without ever creating semi-transparent double-exposure ghosts.
                let activity = disp_mag * 3.6 + crest * 1.8 + filament * 2.0;
                let alpha = smooth(activity / 0.28) * mask;
                let warp_gate = smooth(activity / 0.34) * mask;
                let shift_dip = slope * 14.5 * warp_gate;
                let refr = sample_cauchy(b, x as f32, fy, nx * shift_dip * px_per_dip_x, ny * shift_dip * px_per_dip_y, 0.36);
                let caustic = (1.0 + 0.18 * curvature * warp_gate).clamp(0.86, 1.24);
                let tone_mul = caustic * (1.0 - shade_lip);
                let r = (refr[0] * tone_mul + spec_glint).min(1.0);
                let g = (refr[1] * tone_mul + spec_glint).min(1.0);
                let bl = (refr[2] * tone_mul + spec_glint).min(1.0);
                (r, g, bl, alpha)
            } else {
                // Solid / wallpaper fallback: pure delicate colorless glass meniscus & Fresnel wave.
                let lum = if spec_glint >= shade_lip { 1.0 } else { 0.08 };
                let alpha = (spec_glint * 0.85 + shade_lip * 0.65 + crest * 0.08).clamp(0.0, 0.55) * mask;
                (lum, lum, lum, alpha)
            };
            out[(row + x as usize) * 4..][..4].copy_from_slice(&pack_premul(fr, fg, fb, fa));
        }
    }
}

/// 190ms top-center clear liquid meniscus swelling under surface tension with real Cauchy refraction.
#[allow(clippy::too_many_arguments)]
pub fn render_edge_dwell(out: &mut [u8], bg: Option<&BackdropPatch>, patch: Rect, bw: u32, bh: u32, center_x: f32, pill_w: f32, p: f32) {
    let e = ease_out_cubic(p);
    if e <= 0.002 {
        out.fill(0);
        return;
    }
    let dip_per_x = patch.w / bw.max(1) as f32;
    let dip_per_y = patch.h / bh.max(1) as f32;
    let px_per_dip_x = bw as f32 / patch.w.max(1.0);
    let px_per_dip_y = bh as f32 / patch.h.max(1.0);
    let half_w = (pill_w * (0.26 + 0.30 * e)).max(46.0);
    let dome_h = 24.0 + 18.0 * e;
    let inv_hw = 1.0 / half_w;
    let inv_dh = 1.0 / dome_h;
    let feather = 16.0_f32;

    for y in 0..bh {
        let yd = (y as f32 + 0.5) * dip_per_y;
        let bot_fade = smooth((patch.h - yd) / feather);
        let uy = yd * inv_dh;
        let fy = y as f32;
        let row = y as usize * bw as usize;
        for x in 0..bw {
            let xd = (x as f32 + 0.5) * dip_per_x;
            let side_fade = smooth(xd / feather) * smooth((patch.w - xd) / feather);
            let mask = side_fade * bot_fade;
            if mask <= 0.002 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let dx_dip = xd - center_x;
            let ux = dx_dip * inv_hw;
            let rho = ux.hypot(uy);
            if rho > 1.75 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            // Convex liquid lens swelling from y = 0: bends real background pixels with Cauchy dispersion.
            let dome = (-0.5 * rho * rho * 1.65).exp();
            let rim = (-((rho - 0.85) / 0.18).powi(2)).exp();
            let slope = rho * dome * e;

            // Razor-crisp pure white glass edge reflection along y = 0..2.5 DIP.
            let fil = (-ux * ux * 1.4).exp() * (-yd * yd * 0.25).exp() * (0.22 + 0.48 * e);
            let rim_spec = rim * 0.24 * e;

            let (fr, fg, fb, fa) = if let Some(b) = bg {
                let inv_r = 1.0 / rho.max(1e-4);
                let activity = dome * 2.4 * e + rim * 1.8 * e + fil * 2.2;
                let alpha = smooth(activity / 0.28) * mask;
                let warp_gate = smooth(activity / 0.36) * mask;
                let shift_dip = slope * 9.5 * warp_gate;
                let refr = sample_cauchy(b, x as f32, fy, ux * inv_r * shift_dip * px_per_dip_x, (uy * inv_r * 0.70 + 0.30) * shift_dip * px_per_dip_y, 0.36);
                let caustic = 1.0 + 0.12 * dome * e * warp_gate;
                let spec = ((fil + rim_spec) * mask).min(0.55);
                let r = (refr[0] * caustic + spec).min(1.0);
                let g = (refr[1] * caustic + spec).min(1.0);
                let bl = (refr[2] * caustic + spec).min(1.0);
                (r, g, bl, alpha)
            } else {
                let alpha = (fil * 0.90 + rim_spec * 0.70).clamp(0.0, 0.50) * mask;
                (1.0, 1.0, 1.0, alpha)
            };
            out[(row + x as usize) * 4..][..4].copy_from_slice(&pack_premul(fr, fg, fb, fa));
        }
    }
}

/// Capsule-conformal SDF liquid shockwave when a flying screenshot lands inside the pill:
/// real Snell background refraction + 5-band Cauchy chromatic dispersion + crisp glass caustics.
#[allow(clippy::too_many_arguments)]
pub fn render_pill_land(out: &mut [u8], bg: Option<&BackdropPatch>, patch: Rect, bw: u32, bh: u32, pill: Rect, radius: f32, t: f32) {
    let env = smooth(t / 0.07) * (1.0 - smooth((t - 0.12) / 0.88)).powf(1.3);
    if env <= 0.001 {
        out.fill(0);
        return;
    }
    let e1 = ease_out_cubic(t);
    let reach = 52.0_f32;
    let r1 = 0.02 + 0.92 * e1;
    let sigma1 = 0.125;
    let t2 = ((t - 0.16) / 0.84).clamp(0.0, 1.0);
    let has_w2 = t > 0.16;
    let r2 = 0.01 + 0.78 * ease_out_cubic(t2);
    let sigma2 = 0.098;
    let env2 = if has_w2 { smooth(t2 / 0.14) * (1.0 - smooth((t2 - 0.12) / 0.88)) * 0.45 } else { 0.0 };
    let impact_rim = (1.0 - smooth(t / 0.30)) * smooth(t / 0.05);

    let (pcx, pcy) = (pill.cx(), pill.cy());
    let (hw, hh) = (pill.w * 0.5, pill.h * 0.5);
    let r = radius.min(hw).min(hh).max(2.0);
    let dip_per_x = patch.w / bw.max(1) as f32;
    let dip_per_y = patch.h / bh.max(1) as f32;
    let px_per_dip_x = bw as f32 / patch.w.max(1.0);
    let px_per_dip_y = bh as f32 / patch.h.max(1.0);
    let feather = 12.0_f32;

    for y in 0..bh {
        let yd = (y as f32 + 0.5) * dip_per_y;
        let top_fade = if patch.y <= 0.5 { 1.0 } else { smooth(yd / feather) };
        let bot_fade = smooth((patch.h - yd) / feather);
        let py = yd - pcy;
        let fy = y as f32;
        let row = y as usize * bw as usize;
        for x in 0..bw {
            let xd = (x as f32 + 0.5) * dip_per_x;
            let px = xd - pcx;
            let sdf = sdf_round_box_exact(px, py, hw, hh, r);
            if sdf < -1.5 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let side_fade = smooth(xd / feather) * smooth((patch.w - xd) / feather);
            let mask = side_fade * top_fade * bot_fade * smooth((sdf + 1.5) / 2.5);
            if mask <= 0.002 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            let d = sdf.max(0.0);
            let rho = d / reach;
            let d1 = (rho - r1) / sigma1;
            let h1 = (-0.5 * d1 * d1).exp();
            let s1 = -d1 * h1;
            let curv1 = (1.0 - d1 * d1) * h1;
            let (h2, s2, curv2) = if has_w2 {
                let d2 = (rho - r2) / sigma2;
                let h = (-0.5 * d2 * d2).exp();
                (h * env2, -d2 * h * env2, (1.0 - d2 * d2) * h * env2)
            } else {
                (0.0, 0.0, 0.0)
            };

            let rim_flash = (-d * d * 0.14).exp() * impact_rim * 0.36;
            let crest = (h1 * env + h2).min(1.15);
            let slope = s1 * env + s2;
            let curvature = curv1 * env + curv2 * 0.7;
            let disp_mag = slope.abs();
            if crest < 0.006 && disp_mag < 0.006 && rim_flash < 0.006 {
                out[(row + x as usize) * 4..][..4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            let (nx, ny) = round_box_normal_2d(px, py, hw, hh, r);
            let light_dot = (-0.30 * nx - 0.95 * ny) * slope;
            let spec_glint = light_dot.max(0.0).powf(1.55) * 0.28 + rim_flash * mask;
            let shade_lip = (-light_dot).max(0.0) * 0.16 * mask;

            let (fr, fg, fb, fa) = if let Some(b) = bg {
                let activity = disp_mag * 3.6 + crest * 1.8 + rim_flash * 2.0;
                let alpha = smooth(activity / 0.28) * mask;
                let warp_gate = smooth(activity / 0.34) * mask;
                let shift_dip = slope * 12.5 * warp_gate;
                let refr = sample_cauchy(b, x as f32, fy, nx * shift_dip * px_per_dip_x, ny * shift_dip * px_per_dip_y, 0.36);
                let caustic = (1.0 + 0.18 * curvature * warp_gate).clamp(0.86, 1.24);
                let tone_mul = caustic * (1.0 - shade_lip);
                let r = (refr[0] * tone_mul + spec_glint).min(1.0);
                let g = (refr[1] * tone_mul + spec_glint).min(1.0);
                let bl = (refr[2] * tone_mul + spec_glint).min(1.0);
                (r, g, bl, alpha)
            } else {
                let lum = if spec_glint >= shade_lip { 1.0 } else { 0.08 };
                let alpha = (spec_glint * 0.85 + shade_lip * 0.65 + crest * 0.08).clamp(0.0, 0.52) * mask;
                (lum, lum, lum, alpha)
            };
            out[(row + x as usize) * 4..][..4].copy_from_slice(&pack_premul(fr, fg, fb, fa));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn striped_backdrop(w: u32, h: u32) -> BackdropPatch {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..h {
            for x in 0..w {
                let hi = (x / 10) % 2 == 0;
                let (b, g, r) = if hi { (245, 240, 235) } else { (15, 20, 28) };
                bgra.extend_from_slice(&[b, g, r, 255]);
            }
        }
        BackdropPatch { w, h, bgra }
    }

    fn uniform_backdrop(w: u32, h: u32, col: [u8; 3]) -> BackdropPatch {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            bgra.extend_from_slice(&[col[0], col[1], col[2], 255]);
        }
        BackdropPatch { w, h, bgra }
    }

    #[test]
    fn cauchy_dispersion_splits_real_contrast_edges_and_adds_zero_fake_rainbow_on_uniform_bg() {
        let patch = rect(0.0, 0.0, 320.0, 110.0);
        let (bw, bh) = (320u32, 110u32);

        // 1. High-contrast background: real Cauchy dispersion must produce clear RGB separation!
        let striped = striped_backdrop(bw, bh);
        let mut out = vec![0u8; (bw * bh * 4) as usize];
        render_edge_wave(&mut out, Some(&striped), patch, bw, bh, 160.0, 145.0, 68.0, 0.35, 1.0);
        let mut dispersed = 0usize;
        for (i, px) in out.as_chunks::<4>().0.iter().enumerate() {
            let [b, g, r, a] = *px;
            assert!(b <= a && g <= a && r <= a, "invalid premultiplied pixel {px:?}");
            if a > 40 && r.max(g).max(b) - r.min(g).min(b) >= 24 {
                dispersed += 1;
            }
            let x = i as u32 % bw;
            let y = i as u32 / bw;
            if x == 0 || x == bw - 1 || y == bh - 1 {
                assert!(a <= 12, "hard crop border at ({x},{y}) alpha={a}");
            }
        }
        assert!(dispersed > 400, "real contrast edges should split via Cauchy dispersion, got {dispersed}");

        // 2. Uniform neutral grey background: ZERO fake rainbow colors may be painted!
        let flat = uniform_backdrop(bw, bh, [110, 110, 110]);
        render_edge_wave(&mut out, Some(&flat), patch, bw, bh, 160.0, 145.0, 68.0, 0.35, 1.0);
        for px in out.as_chunks::<4>().0 {
            let [b, g, r, _a] = *px;
            assert!(r.max(g).max(b) - r.min(g).min(b) <= 1, "uniform neutral bg must never get fake rainbow tint: {px:?}");
        }
    }

    #[test]
    fn pill_land_ripple_stays_clear_inside_capsule_and_disperses_outside() {
        let patch = rect(0.0, 0.0, 320.0, 140.0);
        let pill = rect(60.0, 20.0, 200.0, 46.0);
        let (bw, bh) = (320u32, 140u32);
        let bg = striped_backdrop(bw, bh);
        let mut out = vec![0u8; (bw * bh * 4) as usize];
        render_pill_land(&mut out, Some(&bg), patch, bw, bh, pill, 23.0, 0.28);

        for y in 26..60 {
            for x in 86..234 {
                assert_eq!(out[((y * bw + x) * 4 + 3) as usize], 0, "pill interior ({x},{y}) must stay clear");
            }
        }
        let mut outside_dispersed = 0usize;
        for y in 66..125 {
            for x in 55..265 {
                let i = ((y * bw + x) * 4) as usize;
                let [b, g, r, a] = [out[i], out[i + 1], out[i + 2], out[i + 3]];
                if a > 35 && r.max(g).max(b) - r.min(g).min(b) >= 20 {
                    outside_dispersed += 1;
                }
            }
        }
        assert!(outside_dispersed > 250, "expected real Cauchy dispersion outside pill rim, got {outside_dispersed}");
    }

    #[test]
    fn clamp_patch_and_sim_size_stay_bounded_across_high_dpi() {
        let p = clamp_patch(rect(-40.0, -10.0, 600.0, 200.0), (1920.0, 1080.0));
        assert_eq!(p, rect(0.0, 0.0, 560.0, 190.0));
        let (w, h) = sim_size(p, 2.5);
        assert!(w <= MAX_BUF_W && h <= MAX_BUF_H && w >= 2 && h >= 2);
    }
}
