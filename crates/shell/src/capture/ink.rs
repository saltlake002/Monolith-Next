//! Capture annotation rasterizers (rect, arrow, freehand brush, highlighter, numbered badge, mosaic, opaque redact, DirectWrite text).
use super::{Area, Pixels, Point};
use smooth_compose::{Align, Gfx, TextStyle};
use smooth_core::{
    color::{rgb, Color},
    rect,
};

/// Selectable annotation ink swatch (BGRA byte order for software rasterizers + 24-bit RGB for Direct2D).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InkSwatch {
    pub(super) name: &'static str,
    pub(super) rgb: u32,
    pub(super) bgra: [u8; 4],
    pub(super) dark_text: bool,
}

// Vivid coral red (#ff524b) and opaque redaction fill (#0b0d12) in BGRA byte order.
const CORAL: [u8; 4] = [0x4b, 0x52, 0xff, 0xff];
const REDACT: [u8; 4] = [0x12, 0x0d, 0x0b, 0xff];
const HIGHLIGHT_ALPHA: f32 = 0.38;

pub(super) const PALETTE: [InkSwatch; 5] = [
    InkSwatch { name: "珊瑚红", rgb: 0xff524b, bgra: CORAL, dark_text: false },
    InkSwatch { name: "明黄", rgb: 0xfbbf24, bgra: [0x24, 0xbf, 0xfb, 0xff], dark_text: true },
    InkSwatch { name: "翠绿", rgb: 0x22c55e, bgra: [0x5e, 0xc5, 0x22, 0xff], dark_text: false },
    InkSwatch { name: "天蓝", rgb: 0x3b82f6, bgra: [0xf6, 0x82, 0x3b, 0xff], dark_text: false },
    InkSwatch { name: "亮紫", rgb: 0xa855f7, bgra: [0xf7, 0x55, 0xa8, 0xff], dark_text: false },
];

pub(super) fn swatch(index: usize) -> InkSwatch {
    PALETTE[index % PALETTE.len()]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Select,
    Rect,
    Arrow,
    Brush,
    Highlight,
    Number,
    Text,
    Mosaic,
    Redact,
}

impl Tool {
    pub(super) fn uses_color(self) -> bool {
        matches!(self, Self::Rect | Self::Arrow | Self::Brush | Self::Highlight | Self::Number | Self::Text)
    }
}

/// Rasterizes a two-endpoint annotation (`Rect`, `Arrow`, `Redact`) onto an opaque BGRA buffer.
pub(super) fn draw(dst: &mut Pixels, tool: Tool, a: Point, b: Point, scale: f32) {
    if !valid_buffer(dst) {
        return;
    }
    let s = safe_scale(scale);
    match tool {
        Tool::Redact => redact(dst, a, b),
        Tool::Rect => draw_rect(dst, a, b, s, 3.0, PALETTE[0]),
        Tool::Arrow => draw_arrow(dst, a, b, s, 3.2, PALETTE[0]),
        Tool::Brush => draw_brush_colored(dst, &[a, b], scale, 3.5, 0),
        Tool::Highlight => draw_highlight(dst, &[a, b], scale, 18.0, 0),
        Tool::Mosaic => draw_mosaic(dst, &[a, b], (0, 0), scale, 12, 18.0),
        Tool::Select | Tool::Text | Tool::Number => {}
    }
}

/// Rasterizes a styled rectangle with custom stroke width and palette color.
pub(super) fn draw_rect_styled(dst: &mut Pixels, a: Point, b: Point, scale: f32, width: f32, color: usize) {
    if !valid_buffer(dst) {
        return;
    }
    let w = if width.is_finite() { width.clamp(1.5, 24.0) as f64 } else { 3.0 };
    draw_rect(dst, a, b, safe_scale(scale), w, swatch(color));
}

/// Rasterizes a styled arrow with custom stroke width and palette color.
pub(super) fn draw_arrow_styled(dst: &mut Pixels, a: Point, b: Point, scale: f32, width: f32, color: usize) {
    if !valid_buffer(dst) {
        return;
    }
    let w = if width.is_finite() { width.clamp(1.5, 24.0) as f64 } else { 3.2 };
    draw_arrow(dst, a, b, safe_scale(scale), w, swatch(color));
}

/// Rasterizes a smooth antialiased freehand brush polyline with a continuous contrast halo (default coral).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn draw_brush(dst: &mut Pixels, points: &[Point], scale: f32, width: f32) {
    draw_brush_colored(dst, points, scale, width, 0);
}

/// Rasterizes a smooth antialiased freehand brush polyline in the requested palette color.
pub(super) fn draw_brush_colored(dst: &mut Pixels, points: &[Point], scale: f32, width: f32, color: usize) {
    if !valid_buffer(dst) || points.is_empty() {
        return;
    }
    let sw = swatch(color);
    let halo = halo_rgb(sw);
    let s = safe_scale(scale);
    let w = if width.is_finite() { width.clamp(1.5, 24.0) as f64 } else { 3.5 };
    let r = (w * 0.5) * s;
    let border = (1.1 * s).max(1.0);
    let pad = r + border + 1.0;

    let (mut min_x, mut max_x) = (i64::MAX, i64::MIN);
    let (mut min_y, mut max_y) = (i64::MAX, i64::MIN);
    for &(px, py) in points {
        min_x = min_x.min(px as i64);
        max_x = max_x.max(px as i64);
        min_y = min_y.min(py as i64);
        max_y = max_y.max(py as i64);
    }
    let (Some((bx0, bx1)), Some((by0, by1))) =
        (clip_center(min_x as f64 + 0.5 - pad, max_x as f64 + 0.5 + pad, dst.w as i64), clip_center(min_y as f64 + 0.5 - pad, max_y as f64 + 0.5 + pad, dst.h as i64))
    else {
        return;
    };
    let (bw, bh) = ((bx1 - bx0 + 1) as usize, (by1 - by0 + 1) as usize);
    let mut dist = vec![f32::INFINITY; bw * bh];

    let mut raster_seg = |a: Point, b: Point| {
        let (ax, ay, bx, by) = (a.0 as f64 + 0.5, a.1 as f64 + 0.5, b.0 as f64 + 0.5, b.1 as f64 + 0.5);
        let (Some((sx0, sx1)), Some((sy0, sy1))) = (clip_center(ax.min(bx) - pad, ax.max(bx) + pad, dst.w as i64), clip_center(ay.min(by) - pad, ay.max(by) + pad, dst.h as i64)) else {
            return;
        };
        let (sx0, sx1) = (sx0.max(bx0), sx1.min(bx1));
        let (sy0, sy1) = (sy0.max(by0), sy1.min(by1));
        let (vx, vy) = (bx - ax, by - ay);
        let len2 = vx * vx + vy * vy;
        for y in sy0..=sy1 {
            let py = y as f64 + 0.5 - ay;
            let row_off = (y - by0) as usize * bw;
            for x in sx0..=sx1 {
                let px = x as f64 + 0.5 - ax;
                let t = if len2 > 1e-6 { ((px * vx + py * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (px - vx * t).hypot(py - vy * t) as f32;
                let slot = &mut dist[row_off + (x - bx0) as usize];
                if d < *slot {
                    *slot = d;
                }
            }
        }
    };

    if points.len() == 1 {
        raster_seg(points[0], points[0]);
    } else {
        for pair in points.windows(2) {
            raster_seg(pair[0], pair[1]);
        }
    }

    let stride = dst.w as usize * 4;
    let cutoff = (r + border + 1.0) as f32;
    for y in by0..=by1 {
        let row = &mut dst.bgra[y as usize * stride..(y as usize + 1) * stride];
        let drow = &dist[(y - by0) as usize * bw..];
        for x in bx0..=bx1 {
            let d = drow[(x - bx0) as usize];
            if d < cutoff {
                blend_ink(&mut row[x as usize * 4..x as usize * 4 + 4], d as f64 - r, border, sw.bgra, halo);
            }
        }
    }
}

/// Rasterizes a translucent highlighter stroke in a single coverage pass so self-intersections
/// within the same stroke never repeatedly darken and the background remains clearly readable.
pub(super) fn draw_highlight(dst: &mut Pixels, points: &[Point], scale: f32, width: f32, color: usize) {
    if !valid_buffer(dst) || points.is_empty() {
        return;
    }
    let col = swatch(color).bgra;
    let s = safe_scale(scale);
    let w = if width.is_finite() { width.clamp(6.0, 64.0) as f64 } else { 18.0 };
    let r = (w * 0.5) * s;
    let pad = r + 1.5;

    let (mut min_x, mut max_x) = (i64::MAX, i64::MIN);
    let (mut min_y, mut max_y) = (i64::MAX, i64::MIN);
    for &(px, py) in points {
        min_x = min_x.min(px as i64);
        max_x = max_x.max(px as i64);
        min_y = min_y.min(py as i64);
        max_y = max_y.max(py as i64);
    }
    let (Some((bx0, bx1)), Some((by0, by1))) =
        (clip_center(min_x as f64 + 0.5 - pad, max_x as f64 + 0.5 + pad, dst.w as i64), clip_center(min_y as f64 + 0.5 - pad, max_y as f64 + 0.5 + pad, dst.h as i64))
    else {
        return;
    };
    let (bw, bh) = ((bx1 - bx0 + 1) as usize, (by1 - by0 + 1) as usize);
    let mut cov = vec![0u8; bw * bh];

    let mut raster_seg = |a: Point, b: Point| {
        let (ax, ay, bx, by) = (a.0 as f64 + 0.5, a.1 as f64 + 0.5, b.0 as f64 + 0.5, b.1 as f64 + 0.5);
        let (Some((sx0, sx1)), Some((sy0, sy1))) = (clip_center(ax.min(bx) - pad, ax.max(bx) + pad, dst.w as i64), clip_center(ay.min(by) - pad, ay.max(by) + pad, dst.h as i64)) else {
            return;
        };
        let (sx0, sx1) = (sx0.max(bx0), sx1.min(bx1));
        let (sy0, sy1) = (sy0.max(by0), sy1.min(by1));
        let (vx, vy) = (bx - ax, by - ay);
        let len2 = vx * vx + vy * vy;
        for y in sy0..=sy1 {
            let py = y as f64 + 0.5 - ay;
            let row_off = (y - by0) as usize * bw;
            for x in sx0..=sx1 {
                let px = x as f64 + 0.5 - ax;
                let t = if len2 > 1e-6 { ((px * vx + py * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (px - vx * t).hypot(py - vy * t);
                let c = ((r + 0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                let slot = &mut cov[row_off + (x - bx0) as usize];
                if c > *slot {
                    *slot = c;
                }
            }
        }
    };

    if points.len() == 1 {
        raster_seg(points[0], points[0]);
    } else {
        for pair in points.windows(2) {
            raster_seg(pair[0], pair[1]);
        }
    }

    let stride = dst.w as usize * 4;
    for y in by0..=by1 {
        let row = &mut dst.bgra[y as usize * stride..(y as usize + 1) * stride];
        let crow = &cov[(y - by0) as usize * bw..];
        for x in bx0..=bx1 {
            let c = crow[(x - bx0) as usize];
            if c == 0 {
                continue;
            }
            let a = HIGHLIGHT_ALPHA * (c as f32 / 255.0);
            let inv = 1.0 - a;
            let px = &mut row[x as usize * 4..x as usize * 4 + 4];
            for ch in 0..3 {
                px[ch] = (px[ch] as f32 * inv + col[ch] as f32 * a + 0.5) as u8;
            }
            px[3] = 255;
        }
    }
}

/// Computes the physical pixel bounds of a numbered callout dot inside the selection.
pub(super) fn number_bounds(at: Point, size: f32, scale: f32) -> Area {
    let s = safe_scale(scale) as f32;
    let sz = if size.is_finite() { size.clamp(12.0, 48.0) } else { 20.0 };
    let r = (sz * 0.65).clamp(9.0, 28.0);
    let pad = ((r + 5.0) * s).ceil() as i32;
    Area { x: at.0 - pad, y: at.1 - pad, w: pad * 2 + 1, h: pad * 2 + 1 }
}

/// Rasterizes a circular auto-numbered callout badge onto an opaque BGRA buffer via Direct2D/DirectWrite.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_number(gfx: &Gfx, dst: &mut Pixels, tile_origin: Point, at: Point, num: u32, size: f32, scale: f32, color: usize) {
    if !valid_buffer(dst) || num == 0 {
        return;
    }
    let s = safe_scale(scale) as f32;
    let sz = if size.is_finite() { size.clamp(12.0, 48.0) } else { 20.0 };
    let r = (sz * 0.65).clamp(9.0, 28.0);
    let bounds = number_bounds(at, sz, s);
    let (rw, rh) = (bounds.w.clamp(1, 512) as u32, bounds.h.clamp(1, 512) as u32);
    let cx = (at.0 - bounds.x) as f32 / s;
    let cy = (at.1 - bounds.y) as f32 / s;
    let sw = swatch(color);
    let fill = rgb(sw.rgb);
    let fg = if sw.dark_text { rgb(0x111318) } else { Color::WHITE };
    let label = num.to_string();
    let font_size = if num >= 100 {
        r * 0.74
    } else if num >= 10 {
        r * 0.92
    } else {
        r * 1.12
    };

    let Ok(pm) = gfx.offscreen(rw, rh, s, |p| {
        p.circle(cx, cy + 1.2, r + 1.8, Color::BLACK.alpha(0.28));
        p.circle(cx, cy, r + 1.6, Color::WHITE.alpha(0.96));
        p.circle(cx, cy, r, fill);
        let style = TextStyle { size: font_size, weight: 700, align: Align::Center, color: fg, wrap: false };
        p.text(&label, rect(cx - r, cy - r - 0.5, r * 2.0, r * 2.0), style);
    }) else {
        return;
    };

    composite_premultiplied(dst, tile_origin, bounds, rw, rh, &pm);
}

/// Computes the physical pixel block size for mosaic strokes so preview tile alignment matches final draw.
pub(super) fn mosaic_block_px(block: i32, scale: f32) -> i32 {
    ((block.clamp(4, 48) as f32 * safe_scale(scale) as f32).round() as i32).clamp(4, 64)
}

/// Rasterizes a pixelation mosaic brush stroke aligned to a global `(0, 0)` block grid.
/// `tile_origin` is the offset of `dst` within the selection so tiled live previews match final output pixel-for-pixel.
pub(super) fn draw_mosaic(dst: &mut Pixels, points: &[Point], tile_origin: Point, scale: f32, block: i32, radius: f32) {
    if !valid_buffer(dst) || points.is_empty() {
        return;
    }
    let bpx = mosaic_block_px(block, scale);
    let r = (radius.clamp(6.0, 64.0) as f64 * safe_scale(scale)).max(bpx as f64 * 0.75);
    let (dw, dh) = (dst.w as i32, dst.h as i32);

    let (mut min_x, mut max_x) = (i32::MAX, i32::MIN);
    let (mut min_y, mut max_y) = (i32::MAX, i32::MIN);
    for &(px, py) in points {
        min_x = min_x.min(px);
        max_x = max_x.max(px);
        min_y = min_y.min(py);
        max_y = max_y.max(py);
    }
    let pad = r.ceil() as i32 + bpx;
    let gx0 = ((min_x - pad).max(0) + tile_origin.0).div_euclid(bpx);
    let gy0 = ((min_y - pad).max(0) + tile_origin.1).div_euclid(bpx);
    let gx1 = ((max_x + pad).min(dw - 1) + tile_origin.0).div_euclid(bpx);
    let gy1 = ((max_y + pad).min(dh - 1) + tile_origin.1).div_euclid(bpx);
    if gx0 > gx1 || gy0 > gy1 {
        return;
    }

    let stride = dst.w as usize * 4;
    let r2 = r * r;
    for cy in gy0..=gy1 {
        let ly0 = cy * bpx - tile_origin.1;
        let ly1 = ly0 + bpx;
        let (y0, y1) = (ly0.max(0), ly1.min(dh));
        if y0 >= y1 {
            continue;
        }
        let cell_cy = (ly0 + ly1) as f64 * 0.5;
        for cx in gx0..=gx1 {
            let lx0 = cx * bpx - tile_origin.0;
            let lx1 = lx0 + bpx;
            let (x0, x1) = (lx0.max(0), lx1.min(dw));
            if x0 >= x1 {
                continue;
            }
            let cell_cx = (lx0 + lx1) as f64 * 0.5;
            if !near_polyline(points, cell_cx, cell_cy, r2) {
                continue;
            }
            let (mut sb, mut sg, mut sr, mut count) = (0u64, 0u64, 0u64, 0u64);
            for y in y0..y1 {
                let row = &dst.bgra[y as usize * stride..];
                for x in x0..x1 {
                    let i = x as usize * 4;
                    sb += row[i] as u64;
                    sg += row[i + 1] as u64;
                    sr += row[i + 2] as u64;
                    count += 1;
                }
            }
            if count == 0 {
                continue;
            }
            let avg = [((sb + count / 2) / count) as u8, ((sg + count / 2) / count) as u8, ((sr + count / 2) / count) as u8, 255];
            for y in y0..y1 {
                let row = &mut dst.bgra[y as usize * stride..];
                for px in row[x0 as usize * 4..x1 as usize * 4].as_chunks_mut::<4>().0 {
                    px.copy_from_slice(&avg);
                }
            }
        }
    }
}

fn near_polyline(points: &[Point], cx: f64, cy: f64, r2: f64) -> bool {
    if points.len() == 1 {
        let dx = cx - (points[0].0 as f64 + 0.5);
        let dy = cy - (points[0].1 as f64 + 0.5);
        return dx * dx + dy * dy <= r2;
    }
    for pair in points.windows(2) {
        let (ax, ay) = (pair[0].0 as f64 + 0.5, pair[0].1 as f64 + 0.5);
        let (vx, vy) = (pair[1].0 as f64 + 0.5 - ax, pair[1].1 as f64 + 0.5 - ay);
        let (px, py) = (cx - ax, cy - ay);
        let len2 = vx * vx + vy * vy;
        let t = if len2 > 1e-6 { ((px * vx + py * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (dx, dy) = (px - vx * t, py - vy * t);
        if dx * dx + dy * dy <= r2 {
            return true;
        }
    }
    false
}

/// Computes the physical pixel bounds of a text annotation inside the selection.
pub(super) fn text_bounds(gfx: &Gfx, at: Point, text: &str, size: f32, scale: f32) -> Area {
    let s = safe_scale(scale) as f32;
    let sz = size.clamp(12.0, 56.0);
    let line_h = (sz * 1.32).ceil();
    let pad = 6.0_f32;
    let lines: Vec<&str> = if text.is_empty() { vec![" "] } else { text.split('\n').collect() };
    let mut max_w = 18.0_f32;
    for line in &lines {
        let probe = if line.is_empty() { " " } else { *line };
        max_w = max_w.max(gfx.shared.measure(probe, sz, 700, None).0);
    }
    let w_px = ((max_w + pad * 2.0 + 12.0) * s).ceil().max(8.0) as i32;
    let h_px = ((line_h * lines.len().max(1) as f32 + pad * 2.0 + 2.0) * s).ceil().max(8.0) as i32;
    Area { x: at.0 - (pad * s).round() as i32, y: at.1 - (pad * s).round() as i32, w: w_px, h: h_px }
}

/// Rasterizes bold coral text with a crisp contrast outline onto an opaque BGRA buffer via Direct2D/DirectWrite.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn draw_text(gfx: &Gfx, dst: &mut Pixels, tile_origin: Point, at: Point, text: &str, size: f32, scale: f32) {
    draw_text_colored(gfx, dst, tile_origin, at, text, size, scale, 0);
}

/// Rasterizes bold colored text with a high-contrast outline onto an opaque BGRA buffer via Direct2D/DirectWrite.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_text_colored(gfx: &Gfx, dst: &mut Pixels, tile_origin: Point, at: Point, text: &str, size: f32, scale: f32, color: usize) {
    if !valid_buffer(dst) || text.is_empty() {
        return;
    }
    let s = safe_scale(scale) as f32;
    let sz = size.clamp(12.0, 56.0);
    let line_h = (sz * 1.32).ceil();
    let pad = 6.0_f32;
    let bounds = text_bounds(gfx, at, text, sz, s);
    let (rw, rh) = (bounds.w.clamp(1, 4096) as u32, bounds.h.clamp(1, 4096) as u32);
    let sw = swatch(color);
    let ink = rgb(sw.rgb);
    let halo = if sw.dark_text { rgb(0x111318).alpha(0.88) } else { Color::WHITE.alpha(0.95) };
    let shadow = Color::BLACK.alpha(0.32);

    let Ok(pm) = gfx.offscreen(rw, rh, s, |p| {
        let area = p.area();
        let draw_lines = |ox: f32, oy: f32, col: Color| {
            let style = TextStyle { size: sz, weight: 700, align: Align::Left, color: col, wrap: false };
            for (i, line) in text.split('\n').enumerate() {
                if !line.is_empty() {
                    let r = rect(pad + ox, pad + i as f32 * line_h + oy, (area.w - pad + 16.0).max(1.0), line_h);
                    p.text(line, r, style);
                }
            }
        };
        draw_lines(0.0, 1.3, shadow);
        for (ox, oy) in [(-1.2, 0.0), (1.2, 0.0), (0.0, -1.2), (0.0, 1.2), (-0.9, -0.9), (0.9, -0.9), (-0.9, 0.9), (0.9, 0.9)] {
            draw_lines(ox, oy, halo);
        }
        draw_lines(0.0, 0.0, ink);
    }) else {
        return;
    };

    composite_premultiplied(dst, tile_origin, bounds, rw, rh, &pm);
}

fn composite_premultiplied(dst: &mut Pixels, tile_origin: Point, bounds: Area, rw: u32, rh: u32, pm: &[u8]) {
    let (ox, oy) = (bounds.x - tile_origin.0, bounds.y - tile_origin.1);
    let (dw, dh) = (dst.w as i32, dst.h as i32);
    let dst_stride = dst.w as usize * 4;
    let src_stride = rw as usize * 4;
    for sy in 0..rh as i32 {
        let dy = oy + sy;
        if dy < 0 || dy >= dh {
            continue;
        }
        let srow = &pm[sy as usize * src_stride..];
        let drow = &mut dst.bgra[dy as usize * dst_stride..];
        for sx in 0..rw as i32 {
            let dx = ox + sx;
            if dx < 0 || dx >= dw {
                continue;
            }
            let si = sx as usize * 4;
            let sa = srow[si + 3] as u16;
            if sa == 0 {
                continue;
            }
            let di = dx as usize * 4;
            let inv = 255 - sa;
            for c in 0..3 {
                drow[di + c] = srow[si + c].saturating_add(((drow[di + c] as u16 * inv + 127) / 255) as u8);
            }
            drow[di + 3] = 255;
        }
    }
}

fn valid_buffer(dst: &Pixels) -> bool {
    dst.w > 0 && dst.h > 0 && dst.bgra.len() >= (dst.w as usize).saturating_mul(dst.h as usize).saturating_mul(4)
}

fn safe_scale(scale: f32) -> f64 {
    if scale.is_finite() {
        scale.clamp(0.5, 4.0) as f64
    } else {
        1.0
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

fn draw_rect(dst: &mut Pixels, a: Point, b: Point, s: f64, width: f64, sw: InkSwatch) {
    let halo = halo_rgb(sw);
    let (half, border) = (width * 0.5 * s, (1.15 * s).max(1.0));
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
                blend_ink(&mut row[x as usize * 4..x as usize * 4 + 4], d_box.abs() - half, border, sw.bgra, halo);
            }
        }
    }
}

fn draw_arrow(dst: &mut Pixels, a: Point, b: Point, s: f64, width: f64, sw: InkSwatch) {
    let (ax, ay, bx, by) = (a.0 as f64 + 0.5, a.1 as f64 + 0.5, b.0 as f64 + 0.5, b.1 as f64 + 0.5);
    let (vx, vy) = (bx - ax, by - ay);
    let len = vx.hypot(vy);
    if len < 1e-3 {
        return draw_rect(dst, b, b, s, width, sw);
    }
    let halo = halo_rgb(sw);
    // Arrowhead apex sits at `b`; local coordinates measure `t` back along the shaft and `w` laterally.
    let border = (1.15 * s).max(1.0);
    let (pad, ux, uy) = (border + 1.0, vx / len, vy / len);
    let w_scale = (width / 3.2).clamp(0.5, 3.0);
    let head_len = (15.0 * s * (0.65 + 0.35 * w_scale)).min(len * 0.65);
    let (head_hw, t_neck) = (head_len * 0.48, head_len * 0.85);
    let (r_shaft, e2) = ((width * 0.5 * s).min(head_hw * 0.55).max(0.75), head_len * head_len + head_hw * head_hw);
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
            blend_ink(&mut row[x as usize * 4..x as usize * 4 + 4], d_shaft.min(d_head), border, sw.bgra, halo);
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

#[inline]
fn halo_rgb(sw: InkSwatch) -> [u8; 3] {
    if sw.dark_text {
        [24, 20, 18]
    } else {
        [255, 255, 255]
    }
}

/// Composites an antialiased colored stroke over a thin contrast border onto an opaque BGRA pixel.
#[inline]
fn blend_ink(px: &mut [u8], d: f64, border: f64, color: [u8; 4], halo: [u8; 3]) {
    let outer = (border + 0.5 - d).clamp(0.0, 1.0) as f32;
    if outer <= 0.0 {
        return;
    }
    let fill = (0.5 - d).clamp(0.0, 1.0) as f32;
    let (inv_outer, inv_fill) = (1.0 - outer, 1.0 - fill);
    for i in 0..3 {
        let base = px[i] as f32 * inv_outer + halo[i] as f32 * outer;
        px[i] = (base * inv_fill + color[i] as f32 * fill + 0.5) as u8;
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
    #[test]
    fn brush_draws_continuous_polyline_without_internal_halo_seams() {
        let mut p = canvas(64, 48);
        draw_brush(&mut p, &[(8, 24), (28, 24), (28, 40), (48, 40)], 1.0, 4.0);
        // Joint at (28, 24) must be solid coral, never overwritten by a second segment's white halo.
        assert_eq!(pixel(&p, 28, 24), CORAL);
        assert_eq!(pixel(&p, 18, 24), CORAL);
        assert_eq!(pixel(&p, 28, 32), CORAL);
        assert_eq!(pixel(&p, 38, 40), CORAL);
        // Untouched corner stays background.
        assert_eq!(pixel(&p, 58, 6), BG);
    }
    #[test]
    fn mosaic_averages_aligned_blocks_and_matches_tiled_preview_exactly() {
        let mut full = Pixels { w: 48, h: 48, bgra: Vec::with_capacity(48 * 48 * 4) };
        for y in 0..48u32 {
            for x in 0..48u32 {
                full.bgra.extend_from_slice(&[((x * 5) % 256) as u8, ((y * 5) % 256) as u8, (((x + y) * 3) % 256) as u8, 255]);
            }
        }
        let tile_origin = (8, 8);
        let tile_area = Area { x: 8, y: 8, w: 32, h: 32 };
        let mut tile = super::super::FrozenFrame::region(&full, tile_area).unwrap();

        let pts_full = [(14, 14), (30, 26)];
        let pts_tile = [(6, 6), (22, 18)];
        draw_mosaic(&mut full, &pts_full, (0, 0), 1.0, 8, 10.0);
        draw_mosaic(&mut tile, &pts_tile, tile_origin, 1.0, 8, 10.0);

        // Inside the block (16..24, 16..24), all pixels must be uniform and match tiled preview bit-for-bit.
        let c = pixel(&full, 16, 16);
        assert_eq!(c[3], 255);
        for y in 16..24 {
            for x in 16..24 {
                assert_eq!(pixel(&full, x, y), c);
                assert_eq!(pixel(&tile, x - 8, y - 8), c);
            }
        }
        // Outside brush reach stays untouched.
        assert_eq!(pixel(&full, 0, 0), [0, 0, 0, 255]);
    }
    #[test]
    fn text_renders_visible_antialiased_ink_on_opaque_canvas() -> windows::core::Result<()> {
        let gfx = crate::test_gfx()?;
        let mut p = canvas(180, 72);
        let before = p.bgra.clone();
        draw_text(&gfx, &mut p, (0, 0), (16, 14), "Monolith 测试", 20.0, 1.0);
        assert_ne!(p.bgra, before);
        assert!(p.bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        assert!(p.bgra.as_chunks::<4>().0.iter().any(|px| px[2] > 200 && px[0] < 120));
        Ok(())
    }

    #[test]
    fn highlighter_self_intersection_never_darkens_and_keeps_background_visible() {
        // White page with dark text band along y = 24 so background visibility is verified.
        let mut single = Pixels { w: 80, h: 60, bgra: [245, 245, 245, 255].repeat(80 * 60) };
        for x in 10..70u32 {
            let i = ((24 * 80 + x) * 4) as usize;
            single.bgra[i..i + 4].copy_from_slice(&[20, 20, 20, 255]);
        }
        let mut self_crossing = single.clone();
        let mut double_stroke = single.clone();

        // Single straight pass vs figure-8 / back-and-forth self-overlapping single stroke.
        draw_highlight(&mut single, &[(16, 24), (64, 24)], 1.0, 18.0, 1);
        draw_highlight(&mut self_crossing, &[(16, 24), (64, 24), (16, 24), (40, 10), (40, 44), (40, 24)], 1.0, 18.0, 1);

        // At the crossing center (40, 24) and light bg (40, 20), single-stroke self-intersection
        // must match a single pass bit-for-bit (zero repeated darkening).
        assert_eq!(pixel(&self_crossing, 40, 24), pixel(&single, 40, 24));
        assert_eq!(pixel(&self_crossing, 40, 20), pixel(&single, 40, 20));

        // Background remains clearly distinguishable: highlighted dark text stays much darker than highlighted paper.
        let paper_hl = pixel(&single, 40, 20);
        let text_hl = pixel(&single, 40, 24);
        assert_ne!(paper_hl, [245, 245, 245, 255]);
        assert_ne!(paper_hl, PALETTE[1].bgra);
        assert!(paper_hl[1] > text_hl[1] + 90 && paper_hl[2] > text_hl[2] + 90);
        assert!(single.bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 255));

        // Two separate highlighter strokes DO layer naturally (different from one stroke).
        draw_highlight(&mut double_stroke, &[(16, 24), (64, 24)], 1.0, 18.0, 1);
        draw_highlight(&mut double_stroke, &[(40, 10), (40, 44)], 1.0, 18.0, 1);
        assert_ne!(pixel(&double_stroke, 40, 20), pixel(&single, 40, 20));

        // Width scaling widens the highlighted band.
        let (mut thin, mut thick) = (canvas(64, 64), canvas(64, 64));
        draw_highlight(&mut thin, &[(10, 32), (54, 32)], 1.0, 10.0, 2);
        draw_highlight(&mut thick, &[(10, 32), (54, 32)], 1.0, 28.0, 2);
        let span = |p: &Pixels| (0..p.h).filter(|&y| pixel(p, 32, y) != BG).count();
        assert!(span(&thick) > span(&thin) + 12);
    }

    #[test]
    fn palette_colors_and_widths_render_distinctly_for_styled_tools() {
        assert!(PALETTE.len() >= 4);
        // Each palette color produces distinct pixels on Rect, Arrow, and Brush.
        let mut rect_samples = Vec::new();
        let mut brush_samples = Vec::new();
        for (idx, swatch) in PALETTE.iter().enumerate() {
            let mut r = canvas(48, 36);
            draw_rect_styled(&mut r, (8, 8), (38, 28), 1.0, 4.0, idx);
            rect_samples.push(pixel(&r, 20, 8));
            assert_eq!(pixel(&r, 20, 8), swatch.bgra);

            let mut b = canvas(48, 36);
            draw_brush_colored(&mut b, &[(8, 18), (40, 18)], 1.0, 5.0, idx);
            brush_samples.push(pixel(&b, 24, 18));
            assert_eq!(pixel(&b, 24, 18), swatch.bgra);
        }
        for i in 0..PALETTE.len() {
            for j in i + 1..PALETTE.len() {
                assert_ne!(rect_samples[i], rect_samples[j]);
                assert_ne!(brush_samples[i], brush_samples[j]);
            }
        }

        // Thicker styled arrow spans more vertical shaft pixels than thinner styled arrow.
        let (mut thin_a, mut thick_a) = (canvas(64, 48), canvas(64, 48));
        draw_arrow_styled(&mut thin_a, (8, 24), (56, 24), 1.0, 2.0, 3);
        draw_arrow_styled(&mut thick_a, (8, 24), (56, 24), 1.0, 10.0, 3);
        let shaft = |p: &Pixels| (0..p.h).filter(|&y| pixel(p, 20, y) == PALETTE[3].bgra).count();
        assert!(shaft(&thick_a) > shaft(&thin_a) + 4);
    }

    #[test]
    fn numbered_badge_matches_tiled_preview_and_respects_color() -> windows::core::Result<()> {
        let gfx = crate::test_gfx()?;
        let mut full = canvas(96, 96);
        let tile_area = Area { x: 16, y: 12, w: 64, h: 64 };
        let mut tile = super::super::FrozenFrame::region(&full, tile_area).unwrap();

        draw_number(&gfx, &mut full, (0, 0), (48, 44), 12, 22.0, 1.25, 3);
        draw_number(&gfx, &mut tile, (tile_area.x, tile_area.y), (48, 44), 12, 22.0, 1.25, 3);

        assert_eq!(super::super::FrozenFrame::region(&full, tile_area), Some(tile));
        assert!(full.bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        // Blue badge pixels (#3b82f6 -> B=0xf6, G=0x82, R=0x3b) must appear around the circle.
        assert!(full.bgra.as_chunks::<4>().0.iter().any(|px| px[0] > 220 && px[2] < 90));
        // Untouched corner stays background.
        assert_eq!(pixel(&full, 2, 2), BG);
        Ok(())
    }

    #[test]
    fn highlight_and_redaction_never_leak_original_pixels() {
        let mut secret = Pixels { w: 48, h: 32, bgra: Vec::with_capacity(48 * 32 * 4) };
        for y in 0..32u32 {
            for x in 0..48u32 {
                secret.bgra.extend_from_slice(&[((x * 13 + 7) % 251) as u8, ((y * 17 + 29) % 251) as u8, 210, 255]);
            }
        }
        // Order 1: highlight then redact -> redact box is pure opaque REDACT.
        let mut a = secret.clone();
        draw_highlight(&mut a, &[(4, 16), (44, 16)], 1.0, 20.0, 1);
        draw(&mut a, Tool::Redact, (10, 8), (36, 24), 1.0);
        for y in 8..=24 {
            for x in 10..=36 {
                assert_eq!(pixel(&a, x, y), REDACT);
            }
        }

        // Order 2: redact then highlight -> redacted area depends only on REDACT, identical to a solid-REDACT source.
        let mut b = secret.clone();
        draw(&mut b, Tool::Redact, (10, 8), (36, 24), 1.0);
        draw_highlight(&mut b, &[(4, 16), (44, 16)], 1.0, 20.0, 1);

        let mut blank_redact = Pixels { w: 48, h: 32, bgra: REDACT.repeat(48 * 32) };
        draw_highlight(&mut blank_redact, &[(4, 16), (44, 16)], 1.0, 20.0, 1);
        for y in 8..=24 {
            for x in 10..=36 {
                assert_eq!(pixel(&b, x, y), pixel(&blank_redact, x, y));
            }
        }
    }
}
