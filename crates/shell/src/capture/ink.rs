//! Pure-Rust software rasterizer for capture annotations (rect, arrow, redact).
use super::{Pixels, Point};

// Vivid coral red (#ff524b) and opaque redaction fill (#0b0d12) in BGRA byte order.
const CORAL: [u8; 4] = [0x4b, 0x52, 0xff, 0xff];
const REDACT: [u8; 4] = [0x12, 0x0d, 0x0b, 0xff];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Select,
    Rect,
    Arrow,
    Redact,
}

/// Rasterizes a single annotation onto an opaque BGRA buffer using inclusive endpoint coordinates.
pub(super) fn draw(dst: &mut Pixels, tool: Tool, a: Point, b: Point, scale: f32) {
    if tool == Tool::Select || dst.w == 0 || dst.h == 0 || dst.bgra.len() < (dst.w as usize).saturating_mul(dst.h as usize).saturating_mul(4) {
        return;
    }
    let s = if scale.is_finite() { scale.clamp(0.5, 4.0) } else { 1.0 } as f64;
    match tool {
        Tool::Select => {}
        Tool::Redact => redact(dst, a, b),
        Tool::Rect => rect(dst, a, b, s),
        Tool::Arrow => arrow(dst, a, b, s),
    }
}

fn redact(dst: &mut Pixels, a: Point, b: Point) {
    let (w, h) = (dst.w as i64, dst.h as i64);
    let (x0, x1) = ((a.0.min(b.0) as i64).max(0), (a.0.max(b.0) as i64).min(w - 1));
    let (y0, y1) = ((a.1.min(b.1) as i64).max(0), (a.1.max(b.1) as i64).min(h - 1));
    if x0 > x1 || y0 > y1 {
        return;
    }
    let (stride, sx, ex) = (dst.w as usize * 4, x0 as usize * 4, (x1 as usize + 1) * 4);
    // Direct overwrite with alpha = 255 so background pixels never bleed through.
    for y in y0 as usize..=y1 as usize {
        for px in dst.bgra[y * stride + sx..y * stride + ex].as_chunks_mut::<4>().0 {
            px.copy_from_slice(&REDACT);
        }
    }
}

fn rect(dst: &mut Pixels, a: Point, b: Point, s: f64) {
    let (half, border) = (1.5 * s, (1.15 * s).max(1.0));
    let pad = half + border + 1.0;
    let (min_x, max_x, min_y, max_y) = (a.0.min(b.0) as i64, a.0.max(b.0) as i64, a.1.min(b.1) as i64, a.1.max(b.1) as i64);
    let (lx, rx, ly, ry) = (min_x as f64 + 0.5, max_x as f64 + 0.5, min_y as f64 + 0.5, max_y as f64 + 0.5);
    let (Some((x0, x1)), Some((y0, y1))) = (clip_center(lx - pad, rx + pad, dst.w as i64), clip_center(ly - pad, ry + pad, dst.h as i64)) else { return };
    // Skip the hollow interior where distance to every edge exceeds stroke + border + AA.
    let pad_i = pad.ceil() as i64;
    let (ix0, ix1, iy0, iy1) = (min_x + pad_i, max_x - pad_i, min_y + pad_i, max_y - pad_i);
    let (has_hole, stride) = (ix0 <= ix1 && iy0 <= iy1, dst.w as usize * 4);
    for y in y0..=y1 {
        let dy = (ly - (y as f64 + 0.5)).max(y as f64 + 0.5 - ry);
        let row = &mut dst.bgra[y as usize * stride..(y as usize + 1) * stride];
        let spans = if has_hole && (iy0..=iy1).contains(&y) { [(x0, (ix0 - 1).min(x1)), ((ix1 + 1).max(x0), x1)] } else { [(x0, x1), (1, 0)] };
        for (sx, ex) in spans {
            for x in sx..=ex {
                let dx = (lx - (x as f64 + 0.5)).max(x as f64 + 0.5 - rx);
                let d_box = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0);
                blend_ink(&mut row[x as usize * 4..x as usize * 4 + 4], d_box.abs() - half, border);
            }
        }
    }
}

fn arrow(dst: &mut Pixels, a: Point, b: Point, s: f64) {
    let (ax, ay, bx, by) = (a.0 as f64 + 0.5, a.1 as f64 + 0.5, b.0 as f64 + 0.5, b.1 as f64 + 0.5);
    let (vx, vy) = (bx - ax, by - ay);
    let len = vx.hypot(vy);
    if len < 1e-3 {
        return rect(dst, b, b, s);
    }
    // Arrowhead apex sits at `b`; local coordinates measure `t` back along the shaft and `w` laterally.
    let border = (1.15 * s).max(1.0);
    let (pad, ux, uy) = (border + 1.0, vx / len, vy / len);
    let head_len = (15.0 * s).min(len * 0.65);
    let (head_hw, t_neck) = (head_len * 0.48, head_len * 0.85);
    let (r_shaft, e2) = ((1.6 * s).min(head_hw * 0.55).max(0.75), head_len * head_len + head_hw * head_hw);
    let (base_x, base_y, nx, ny, r_pad) = (bx - ux * head_len, by - uy * head_len, -uy * head_hw, ux * head_hw, r_shaft + pad);
    let (min_x, max_x) = ((ax - r_pad).min(bx - pad).min(base_x + nx - pad).min(base_x - nx - pad), (ax + r_pad).max(bx + pad).max(base_x + nx + pad).max(base_x - nx + pad));
    let (min_y, max_y) = ((ay - r_pad).min(by - pad).min(base_y + ny - pad).min(base_y - ny - pad), (ay + r_pad).max(by + pad).max(base_y + ny + pad).max(base_y - ny + pad));
    let (Some((x0, x1)), Some((y0, y1))) = (clip_center(min_x, max_x, dst.w as i64), clip_center(min_y, max_y, dst.h as i64)) else { return };
    let (max_w, stride) = (head_hw.max(r_shaft) + pad, dst.w as usize * 4);
    for y in y0..=y1 {
        let ry = y as f64 + 0.5 - by;
        // Narrow each scanline to the strip around the arrow axis to skip empty diagonal area.
        let (rx0, rx1) = if uy.abs() > 1e-3 {
            let (xc, xh) = (bx + ry * (ux / uy), max_w / uy.abs());
            ((xc - xh - 0.5).floor().clamp(x0 as f64, (x1 + 1) as f64) as i64, (xc + xh - 0.5).ceil().clamp((x0 - 1) as f64, x1 as f64) as i64)
        } else {
            (x0, x1)
        };
        let row = &mut dst.bgra[y as usize * stride..(y as usize + 1) * stride];
        for x in rx0..=rx1 {
            let rx = x as f64 + 0.5 - bx;
            let (t, w) = (-(rx * ux + ry * uy), (ry * ux - rx * uy).abs());
            let d_shaft = (t - t.clamp(t_neck, len)).hypot(w) - r_shaft;
            let k1 = ((t * head_len + w * head_hw) / e2).clamp(0.0, 1.0);
            let dist = ((t - head_len * k1).powi(2) + (w - head_hw * k1).powi(2)).min((t - head_len).powi(2) + (w - w.clamp(0.0, head_hw)).powi(2)).sqrt();
            let d_head = if t <= head_len && w * head_len <= t * head_hw { -dist } else { dist };
            blend_ink(&mut row[x as usize * 4..x as usize * 4 + 4], d_shaft.min(d_head), border);
        }
    }
}

/// Clips a pixel-center range `[lo, hi]` to valid pixel indices `0..limit`.
fn clip_center(lo: f64, hi: f64, limit: i64) -> Option<(i64, i64)> {
    if limit <= 0 || hi < 0.5 || lo > limit as f64 - 0.5 {
        return None;
    }
    let (a, b) = ((lo - 0.5).floor().max(0.0) as i64, (hi - 0.5).ceil().min((limit - 1) as f64) as i64);
    (a <= b).then_some((a, b))
}

/// Composites an antialiased coral stroke over a thin white border onto an opaque BGRA pixel.
#[inline]
fn blend_ink(px: &mut [u8], d: f64, border: f64) {
    let outer = (border + 0.5 - d).clamp(0.0, 1.0) as f32;
    if outer <= 0.0 {
        return;
    }
    let fill = (0.5 - d).clamp(0.0, 1.0) as f32;
    let (inv_outer, inv_fill) = (1.0 - outer, 1.0 - fill);
    for i in 0..3 {
        let base = px[i] as f32 * inv_outer + 255.0 * outer;
        px[i] = (base * inv_fill + CORAL[i] as f32 * fill + 0.5) as u8;
    }
    px[3] = 255;
}

#[cfg(test)]
mod tests {
    use super::*;
    const BG: [u8; 4] = [20, 24, 28, 255];
    fn canvas(w: u32, h: u32) -> Pixels {
        Pixels { w, h, bgra: BG.repeat((w * h) as usize) }
    }
    fn pixel(p: &Pixels, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.w + x) * 4) as usize;
        p.bgra[i..i + 4].try_into().unwrap()
    }
    #[test]
    fn select_noop_and_redact_closed_reversed_clipped() {
        let mut p = Pixels { w: 10, h: 8, bgra: (0..320u32).map(|i| (i * 19 % 251) as u8).collect() };
        let orig = p.bgra.clone();
        draw(&mut p, Tool::Select, (1, 1), (8, 6), 1.5);
        assert_eq!(p.bgra, orig);
        draw(&mut p, Tool::Redact, (6, 5), (2, 2), 1.0);
        for y in 0..p.h {
            for x in 0..p.w {
                let i = ((y * p.w + x) * 4) as usize;
                assert_eq!(pixel(&p, x, y), if (2..=6).contains(&x) && (2..=5).contains(&y) { REDACT } else { orig[i..i + 4].try_into().unwrap() });
            }
        }
        draw(&mut p, Tool::Redact, (12, -3), (8, 1), 1.0);
        assert_eq!((pixel(&p, 8, 0), pixel(&p, 9, 1)), (REDACT, REDACT));
        assert_ne!(pixel(&p, 7, 0), REDACT);
        let snap = p.bgra.clone();
        draw(&mut p, Tool::Redact, (-9, -9), (-1, -1), 1.0);
        draw(&mut p, Tool::Redact, (i32::MAX, 0), (i32::MAX, 5), 1.0);
        assert_eq!(p.bgra, snap);
    }
    #[test]
    fn rect_reversed_bordered_hidpi_and_clipped() {
        let (mut a, mut b, mut hi) = (canvas(40, 32), canvas(40, 32), canvas(40, 32));
        draw(&mut a, Tool::Rect, (6, 6), (28, 22), 1.0);
        draw(&mut b, Tool::Rect, (28, 22), (6, 6), 1.0);
        draw(&mut hi, Tool::Rect, (6, 6), (28, 22), 2.0);
        assert_eq!(a.bgra, b.bgra);
        assert_eq!((pixel(&a, 6, 6), pixel(&a, 17, 6), pixel(&a, 17, 14)), (CORAL, CORAL, BG));
        assert_eq!((pixel(&a, 17, 4), pixel(&a, 17, 8)), ([255; 4], [255; 4]));
        assert!((0..14).filter(|&y| pixel(&hi, 17, y) == CORAL).count() > (0..14).filter(|&y| pixel(&a, 17, y) == CORAL).count());
        let mut edge = canvas(20, 20);
        draw(&mut edge, Tool::Rect, (-20, -20), (10, 10), 1.0);
        assert_eq!(pixel(&edge, 10, 10), CORAL);
        draw(&mut edge, Tool::Rect, (i32::MIN, i32::MIN), (i32::MAX, i32::MAX), 1.0);
    }
    #[test]
    fn arrow_head_at_b_end_reversed_diagonal_and_edges() {
        let span = |p: &Pixels, x: u32| (0..p.h).filter(|&y| pixel(p, x, y) != BG).count();
        let (mut fwd, mut rev, mut edge) = (canvas(60, 40), canvas(60, 40), canvas(40, 32));
        draw(&mut fwd, Tool::Arrow, (8, 20), (48, 20), 1.0);
        draw(&mut rev, Tool::Arrow, (48, 20), (8, 20), 1.0);
        assert_eq!(pixel(&fwd, 20, 20), CORAL);
        assert!(pixel(&fwd, 20, 18)[0] > 200 && pixel(&fwd, 20, 18)[1] > 200);
        assert!(span(&fwd, 38) > span(&fwd, 18) + 3 && span(&rev, 18) > span(&rev, 38) + 3);
        draw(&mut edge, Tool::Arrow, (-10, -5), (30, 25), 1.5);
        assert_eq!(pixel(&edge, 10, 10), CORAL);
        draw(&mut edge, Tool::Arrow, (5, 5), (5, 5), 1.0);
        assert_eq!(pixel(&edge, 5, 5), CORAL);
    }
}
