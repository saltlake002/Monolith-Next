//! Curved glass. The compositor blurs the interior. Four narrow strips outside
//! the shape supply colour for the refracted edge.
use crate::{Gfx, Layer};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use windows::core::*;
use windows::Win32::Graphics::Gdi::*;
use windows::UI::Composition::*;

fn bell(x: f32, centre: f32, width: f32) -> f32 {
    (-((x - centre) / width).powi(2)).exp()
}

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

// Depth from a rounded rectangle and its unit surface normal, in the
// unscaled corner of a nine-grid. Flat stretches share the adjacent normals.
fn section(x: f32, y: f32, r: f32) -> (f32, f32, f32) {
    let u = (x.abs() - 1.).max(0.) * x.signum();
    let v = (y.abs() - 1.).max(0.) * y.signum();
    let len = u.hypot(v).max(0.001);
    (r - len, u / len, v / len)
}

fn ray(d: f32, width: f32) -> f32 {
    // The steepest change in the normal is at the outermost part of the bevel.
    let t = (1. - d / width).clamp(0., 1.);
    (1. - (1. - t * t).sqrt()).sqrt()
}

fn specular(d: f32, nx: f32, ny: f32, k: f32) -> [u8; 4] {
    let z = d / k;
    let light = (-0.56 * nx - 0.83 * ny).clamp(-1., 1.);
    let bright = light.max(0.).powi(4);
    let bounce = (-light).max(0.).powi(5);
    let glint = bright + 0.86 * bounce;
    let side = (0.84 * nx - 0.54 * ny).abs().min(1.).powi(8);
    let fresnel = bell(z, 0.62, 0.60) * (0.14 + 0.82 * glint + 0.34 * side);
    let focus = bell(z, 1.55 + 1.7 * (1. - glint), 0.82) * (0.032 + 0.39 * glint + 0.13 * side);
    let spill = bell(z, 3., 3.6) * (0.018 + 0.105 * glint);
    let shade = bell(z, 2.7, 1.45) * (0.135 - 0.095 * glint);
    let a = (fresnel + focus + spill + shade).min(1.);
    let byte = |x: f32| (255. * x.clamp(0., a)).round() as u8;
    [byte(fresnel + focus + spill), byte(fresnel + focus * 0.92 + spill * 0.94), byte(fresnel + focus * 0.76 + spill * 0.77), byte(a)]
}

fn profile(gfx: &Rc<Gfx>, radius: f32, pixel: impl Fn(f32, f32, f32) -> [u8; 4]) -> Result<CompositionNineGridBrush> {
    let inset = radius.ceil();
    let n = inset as u32 * 2 + 2;
    let mut buf = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (d, nx, ny) = section(x as f32 - inset - 0.5, y as f32 - inset - 0.5, inset);
            let px = if d < -0.5 { [0; 4] } else { pixel(d.max(0.), nx, ny) };
            buf.extend_from_slice(&px);
        }
    }
    let surface = gfx.layer()?;
    surface.paint(n as f32, n as f32, 1., |p| p.raw(n, n, &buf))?;
    surface.stretch()?;
    let brush = gfx.compositor.CreateNineGridBrush()?;
    brush.SetSource(surface.brush())?;
    brush.SetInsets(inset)?;
    Ok(brush)
}

fn add(parent: &SpriteVisual, brush: impl Param<CompositionBrush>) -> Result<()> {
    let layer = parent.Compositor()?.CreateSpriteVisual()?;
    layer.SetRelativeSizeAdjustment(windows_numerics::Vector2 { X: 1., Y: 1. })?;
    layer.SetBrush(brush)?;
    parent.Children()?.InsertAtTop(&layer)
}

pub fn prepare(gfx: &Rc<Gfx>, parent: &SpriteVisual, r: f32, k: f32) -> Result<()> {
    parent.Children()?.RemoveAll()?;
    let shine = profile(gfx, r, |d, x, y| specular(d, x, y, k))?;
    add(parent, &shine)
}

struct Tap {
    dst: usize,
    src: usize,
    alpha: u8,
}
struct Border {
    w: i32,
    h: i32,
    band: i32,
    top: i32,
}

impl Border {
    fn stride(&self) -> i32 {
        self.w + 2 * self.band
    }
    fn len(&self) -> usize {
        (self.stride() * (self.h + self.band + self.top) * 4) as usize
    }
    fn map(&self, r: f32, k: f32) -> Vec<Tap> {
        let (hw, hh) = (self.w as f32 * 0.5, self.h as f32 * 0.5);
        let width = (r * 0.52).min(12. * k);
        let mut taps = vec![];
        for y in 0..self.h {
            for x in 0..self.w {
                let px = x as f32 + 0.5 - hw;
                let py = y as f32 + 0.5 - hh;
                if hw - px.abs() > r && hh - py.abs() > r {
                    continue;
                }
                let u = (px.abs() - hw + r).max(0.) * px.signum();
                let v = (py.abs() - hh + r).max(0.) * py.signum();
                let len = u.hypot(v);
                let d = r - len;
                if !(0.0..width).contains(&d) {
                    continue;
                }
                let bend = ray(d, width);
                // Trace the normal to the exterior. Compress the footprint near the screen edge.
                let (nx, ny) = (u / len, v / len);
                let tx = (hw - px.abs()) / nx.abs().max(0.0001);
                let ty = (hh - py.abs()) / ny.abs().max(0.0001);
                let room = if ty < tx && ny < 0. { self.top } else { self.band };
                let dist = tx.min(ty) + 1.5 + (room - 2).max(0) as f32 * bend;
                // Magnification along the tangent bends lines crossing a straight edge too.
                // Fade it out where the normal itself turns around the corner.
                let pull = width * 1.82 * bend * bend;
                let dx = nx * dist - ny.abs().powi(6) * px / hw * pull;
                let dy = ny * dist - nx.abs().powi(6) * py / hh * pull;
                let sx = (x + dx.round() as i32).clamp(-self.band, self.w + self.band - 1);
                let sy = (y + dy.round() as i32).clamp(-self.top, self.h + self.band - 1);
                if (0..self.w).contains(&sx) && (0..self.h).contains(&sy) {
                    continue;
                }
                let alpha = (smooth(bend * 1.58) * 0.76 * 255.) as u8;
                taps.push(Tap { dst: ((y * self.w + x) * 4) as usize, src: (((sy + self.top) * self.stride() + sx + self.band) * 4) as usize, alpha });
            }
        }
        taps
    }

    fn sample(&self, x: i32, y: i32, draw: impl FnOnce(&[u8])) -> Result<()> {
        let (w, h, n, t) = (self.w, self.h, self.band, self.top);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: self.stride(), biHeight: -(h + t + n), biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        unsafe {
            let mut ptr = std::ptr::null_mut();
            let dib = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut ptr, None, 0)?;
            let src = GetDC(None);
            let dc = CreateCompatibleDC(Some(src));
            let old = SelectObject(dc, dib.into());
            let result = (|| -> Result<()> {
                if src.is_invalid() || dc.is_invalid() || old.is_invalid() || ptr.is_null() {
                    return Err(Error::from_thread());
                }
                // The scanlines between the strips must also be initialised before
                // exposing the contiguous buffer to Rust.
                ptr.cast::<u8>().write_bytes(0, self.len());
                // Keep the text-bearing centre out of the copy, even transiently.
                for (left, top, width, height) in [(-n, -t, w + 2 * n, t), (-n, h, w + 2 * n, n), (-n, 0, n, h), (w, 0, n, h)] {
                    BitBlt(dc, left + n, top + t, width, height, Some(src), x + left, y + top, SRCCOPY)?;
                }
                GdiFlush().ok()?;
                draw(std::slice::from_raw_parts(ptr.cast::<u8>(), self.len()));
                Ok(())
            })();
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            ReleaseDC(None, src);
            let _ = DeleteObject(dib.into());
            result
        }
    }
}

pub struct Refraction {
    surface: Layer,
    border: Border,
    taps: Vec<Tap>,
    pixels: Vec<u8>,
    next: Instant,
}
impl Refraction {
    pub fn new(gfx: &Rc<Gfx>, parent: &SpriteVisual, shape: crate::Shape, k: f32) -> Result<Self> {
        let r = shape.rect;
        let w = r.w.round() as i32;
        let h = r.h.round() as i32;
        let band = (18. * k).round() as i32;
        let top = band.min(r.y.floor() as i32);
        let border = Border { w, h, band, top };
        let taps = border.map(shape.radius.min(r.h / 2.), k);
        let surface = gfx.layer()?;
        parent.Children()?.InsertAtBottom(&surface.visual)?;
        Ok(Self { surface, border, taps, pixels: vec![0; (w * h * 4) as usize], next: Instant::now() })
    }
    pub fn detach(self, parent: &SpriteVisual) {
        if let Ok(children) = parent.Children() {
            let _ = children.Remove(&self.surface.visual);
        }
    }

    pub fn update(&mut self, now: Instant, x: i32, y: i32) -> Result<()> {
        if now < self.next {
            return Ok(());
        }
        self.next = now + Duration::from_millis(if self.border.h < 100 { 130 } else { 65 });
        let mut changed = false;
        self.border.sample(x, y, |bg| {
            for tap in &self.taps {
                let p = &mut self.pixels[tap.dst..tap.dst + 4];
                let a = tap.alpha;
                let source = &bg[tap.src..tap.src + 3];
                let channel = |v: u8| ((v as u16 * a as u16 + 127) / 255) as u8;
                let pixel = [channel(source[0]), channel(source[1]), channel(source[2]), a];
                if p != pixel {
                    p.copy_from_slice(&pixel);
                    changed = true;
                }
            }
        })?;
        if changed || self.surface.stale() {
            let (w, h) = (self.border.w, self.border.h);
            self.surface.paint(w as f32, h as f32, 1., |p| p.raw(w as u32, h as u32, &self.pixels))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_refracted_texel_comes_from_outside_the_window() {
        for (w, h, r) in [(222, 38, 19.), (416, 428, 32.), (624, 642, 48.)] {
            let b = Border { w, h, band: 18, top: 9 };
            let taps = b.map(r, 1.);
            assert!(taps.len() > w as usize * 5);
            for tap in taps {
                assert!(tap.dst + 4 <= (w * h * 4) as usize && tap.src + 4 <= b.len());
                let x = (tap.src as i32 / 4) % b.stride() - b.band;
                let y = (tap.src as i32 / 4) / b.stride() - b.top;
                assert!(x < 0 || x >= w || y < 0 || y >= h);
            }
        }
    }
    #[test]
    fn straight_lines_turn_inwards_at_the_bevel() {
        let b = Border { w: 416, h: 428, band: 18, top: 9 };
        let taps = b.map(32., 1.);
        let source_x = |row| {
            let tap = taps.iter().find(|t| t.dst == ((row * b.w + 340) * 4) as usize).unwrap();
            tap.src as i32 / 4 % b.stride() - b.band
        };
        assert!(source_x(0) + 5 < source_x(9));
    }

    #[test]
    fn lens_flattens_and_highlight_is_premultiplied() {
        for d in 0..32 {
            let z = d as f32;
            assert!(ray(z, 12.) >= ray(z + 1., 12.));
            let [b, g, r, a] = specular(z, -0.6, -0.8, 1.);
            assert!(b <= a && g <= a && r <= a);
        }
        assert_eq!(ray(12., 12.), 0.);
        assert_eq!(ray(0., 12.), 1.);
        assert_eq!(section(0., -19.5, 19.), (0.5, 0., -1.));
    }
}
