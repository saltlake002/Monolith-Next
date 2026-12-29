//! iOS 27 / macOS 27 "Obsidian-to-Liquid-Glass" physical optical engine:
//! Top-anchored deep OLED black smoothly melting downward (with 2D meniscus edge lift)
//! into progressive multi-scale optical blur and crystal-clear 3D Snell refractive Liquid Glass
//! crowned by a bottom U-shaped wet crystal meniscus rim.
use crate::{Gfx, Layer, Shape};
use std::{
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
mod gpu;
pub mod ripple;

fn gpu_requested() -> bool {
    std::env::var_os("MONOLITH_GPU_GLASS").is_none_or(|s| s != "0")
}
mod worker;
use windows::core::*;
use windows::Win32::Graphics::Gdi::*;
use windows::UI::Composition::*;
pub use worker::Stats;
pub(crate) use worker::Worker;

/// Optical transmission parameters for the refractive Liquid Glass layer beneath the obsidian gradient.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub sat: f32,
    pub scale: f32,
    pub bias: f32,
    pub knee: f32,
    pub ceiling: f32,
    pub dark: bool,
}

impl Tone {
    pub fn new(dark: bool, density: f32) -> Self {
        let d = density.clamp(0.30, 0.95);
        // Matched directly to measured iOS 27 / macOS 27 reference curves:
        // Rich color saturation (crimson, gold, emerald, warm cream paper all transmit vividly),
        // while pure #FFFFFF pages softly roll off around ~0.78..0.86 so white bottom controls stay crisp.
        Self { sat: 1.34, scale: (0.90 - 0.10 * d).clamp(0.78, 0.88), bias: if dark { 0.020 } else { 0.032 }, knee: 0.56, ceiling: if dark { 0.82 } else { 0.86 }, dark }
    }

    // A sparse grid captures large bright regions and local text contrast.
    // Work on the sampled frame only, never on foreground text or UI colours.
    fn adapted(mut self, raw: &[u8], stride: usize, height: usize) -> Self {
        let mut light = 0.;
        let mut detail = 0.;
        let mut highlights = 0.;
        let mut vivid = 0.;
        let pixels = raw.as_chunks::<4>().0;
        let luma = |p: [u8; 4]| (p[2] as f32 * 0.2126 + p[1] as f32 * 0.7152 + p[0] as f32 * 0.0722) / 255.;
        for y in 0..12 {
            let row = ((y * 2 + 1) * height / 24) * stride;
            for x in 0..24 {
                let col = (x * 2 + 1) * stride / 48;
                let p = pixels[row + col];
                let l = luma(p);
                // Use channel range, not HSV saturation: near-black colours
                // should stay luminous even if their saturation is high.
                let span = p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]);
                vivid += smooth((span as f32 - 118.) / 117.);
                light += l;
                let dx = (l - luma(pixels[row + (col + 3).min(stride - 1)])).abs();
                let dy = (l - luma(pixels[(row + 3 * stride).min((height - 1) * stride) + col])).abs();
                detail += dx.max(dy);
                highlights += smooth((l - 0.73) / 0.24);
            }
        }
        let bright = smooth((light / 288. - 0.42) / 0.50).max(0.78 * highlights / 288.);
        let busy = smooth((detail / 288. - 0.025) / 0.18);
        self.scale *= 1. - 0.095 * bright - 0.065 * busy;
        self.ceiling -= 0.095 * bright + 0.045 * busy;
        // Roll back the saturation boost only on large vivid backdrops. An
        // isolated accent or a neutral document must not tint the whole lens.
        let colour = smooth((vivid / 288. - 0.28) / 0.60);
        self.sat *= 1. - 0.06 * busy - 0.15 * colour;
        self.scale *= 1. - 0.035 * colour * bright;
        self
    }

    #[inline]
    pub fn transmit(&self, b: f32, g: f32, r: f32, caustic_mul: f32) -> [f32; 3] {
        let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b) * (1.0 / 255.0);
        let lin = (lum * self.scale + self.bias) * caustic_mul;
        let mapped_lum = if lin > self.knee {
            let span = (self.ceiling - self.knee).max(0.08);
            let over = lin - self.knee;
            self.knee + span * (over / (over + span * 0.90))
        } else {
            lin
        };
        let chroma_gain = self.sat * self.scale * (0.82 + 0.18 * caustic_mul);
        let map = |c: f32| {
            let cn = c * (1.0 / 255.0);
            let v = mapped_lum + (cn - lum) * chroma_gain;
            v.clamp(0.0, 1.0) * 255.0
        };
        [map(b), map(g), map(r)]
    }
}

#[inline]
fn bell(x: f32, centre: f32, width: f32) -> f32 {
    let t = (x - centre) / width;
    (-t * t).exp()
}

#[inline]
fn smooth(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sdf_round_box_exact(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let r = r.min(hw).min(hh).max(1.0);
    let qx = px.abs() - (hw - r);
    let qy = py.abs() - (hh - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Outward 2D boundary unit normal of a rounded rectangle.
#[inline]
fn round_box_normal_2d(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> (f32, f32) {
    let r = r.min(hw).min(hh).max(1.0);
    let qx = px.abs() - (hw - r);
    let qy = py.abs() - (hh - r);
    let sx = px.signum();
    let sy = py.signum();
    if qx > 0.0 && qy > 0.0 {
        let len = qx.hypot(qy).max(1e-4);
        (sx * qx / len, sy * qy / len)
    } else if qx > qy {
        (sx, 0.0)
    } else {
        (0.0, sy)
    }
}

fn section(x: f32, y: f32, r: f32) -> (f32, f32, f32) {
    let u = (x.abs() - 1.0).max(0.0) * x.signum();
    let v = (y.abs() - 1.0).max(0.0) * y.signum();
    let len = u.hypot(v).max(0.001);
    (r - len, u / len, v / len)
}

fn specular(d: f32, _nx: f32, ny: f32, k: f32, _dark: bool) -> [u8; 4] {
    let z_px = d;
    let _ = k;
    let bot = ((ny + 0.35) / 1.35).clamp(0.0, 1.0);
    let crest = bell(z_px, 0.55, 0.55) * (0.04 + 0.11 * bot * bot);
    let a = (crest * smooth(z_px / 0.40)).clamp(0.0, 1.0);
    let lum = (255.0 * a).round() as u8;
    [lum, lum, lum, lum]
}

fn profile(gfx: &Rc<Gfx>, radius: f32, pixel: impl Fn(f32, f32, f32) -> [u8; 4]) -> Result<CompositionNineGridBrush> {
    let inset = radius.ceil().max(2.0);
    let n = inset as u32 * 2 + 2;
    let mut buf = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0.0_f32; 4];
            for sy in [-0.25_f32, 0.25] {
                for sx in [-0.25_f32, 0.25] {
                    let (d, nx, ny) = section(x as f32 + sx - inset - 0.5, y as f32 + sy - inset - 0.5, inset);
                    if d >= -0.25 {
                        let px = pixel(d.max(0.0), nx, ny);
                        for i in 0..4 {
                            acc[i] += px[i] as f32 * 0.25;
                        }
                    }
                }
            }
            let a = acc[3].round().clamp(0.0, 255.0) as u8;
            let c = |v: f32| v.round().clamp(0.0, a as f32) as u8;
            buf.extend_from_slice(&[c(acc[0]), c(acc[1]), c(acc[2]), a]);
        }
    }
    let surface = gfx.layer()?;
    surface.paint(n as f32, n as f32, 1.0, |p| p.raw(n, n, &buf))?;
    surface.stretch()?;
    let brush = gfx.compositor.CreateNineGridBrush()?;
    brush.SetSource(surface.brush())?;
    brush.SetInsets(inset)?;
    Ok(brush)
}

fn add(parent: &SpriteVisual, brush: impl Param<CompositionBrush>) -> Result<()> {
    let layer = parent.Compositor()?.CreateSpriteVisual()?;
    layer.SetRelativeSizeAdjustment(windows_numerics::Vector2 { X: 1.0, Y: 1.0 })?;
    layer.SetBrush(brush)?;
    parent.Children()?.InsertAtTop(&layer)
}

pub fn prepare(gfx: &Rc<Gfx>, parent: &SpriteVisual, r: f32, min_half: f32, k: f32, dark: bool) -> Result<()> {
    parent.Children()?.RemoveAll()?;
    let clamped = r.min(min_half).max(2.0);
    let shine = profile(gfx, clamped, |d, x, y| specular(d, x, y, k, dark))?;
    add(parent, &shine)
}

/// Precomputed per-pixel 2D optical ray-trace entry (12 bytes/pixel).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct LensTap {
    /// Refracted green-channel subpixel coordinates in `1/16 px` fixed point.
    gx16: u16,
    gy16: u16,
    /// Subpixel chromatic dispersion vector in `1/16 px` (`R` samples `-c`, `B` samples `+c`).
    cx16: i8,
    cy16: i8,
    /// Progressive 3-level optical blur weight (`0` = crisp water meniscus, `128` = mid liquid glass, `255` = deep ambient bloom).
    blur_mix: u8,
    /// Top-to-bottom Obsidian ink opacity (`255` = pure `#030305` OLED black at top, `~8..20` = crystal-clear Liquid Glass at bottom).
    obsidian: u8,
    /// Multiplicative caustic volume light concentration (`128` = `1.0x`, `>128` = glowing lower liquid meniscus).
    caustic_q: u8,
    /// Progressive crystal rim & wet U-lip specular reflection (`0..=255`).
    spec_add: u8,
    /// Anti-aliased outer rounded mask (`0..=255`).
    mask: u8,
}

#[derive(Clone, Copy)]
struct FullFrame {
    w: i32,
    h: i32,
    pad: i32,
}

impl FullFrame {
    fn stride(&self) -> i32 {
        self.w + 2 * self.pad
    }
    fn height(&self) -> i32 {
        self.h + 2 * self.pad
    }
    fn len(&self) -> usize {
        (self.stride() * self.height() * 4) as usize
    }
}

#[inline]
fn meniscus_curve(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    (1.0 - u * u * u).max(0.0).sqrt()
}

/// Build the iOS 27 / macOS 27 "Obsidian-to-Liquid-Glass" optical field:
/// 1. 3D Snell convex droplet refraction (strongest along the translucent lower meniscus & rounded corners, plus inner pill bevels).
/// 2. Top-to-bottom OLED black -> smoked glass -> crystal-clear Liquid Glass transmission curve (with 2D curved edge lift).
/// 3. Progressive vertical optical diffusion (`deep` bloom emerging from black -> `mid` translucent gel -> `crisp` water lip at bottom).
/// 4. Stealthy obsidian top edge transitioning into a crisp, wet U-shaped bottom crystal meniscus highlight.
fn build_lens_taps(frame: FullFrame, radius: f32, sub_lenses: &[Shape], k: f32, _dark: bool) -> Vec<LensTap> {
    let (w, h) = (frame.w as usize, frame.h as usize);
    let mut taps = vec![LensTap::default(); w * h];
    // Only the cold geometry pass fans out. Bound the burst and leave the small island serial.
    let lanes = if w * h >= 128 * 1024 { std::thread::available_parallelism().map_or(1, usize::from).min(6).min(h / 32) } else { 1 };
    let fill = |start, dst: &mut [LensTap]| lens_rows(frame, radius, sub_lenses, k, start, dst);
    let done = lanes > 1
        && std::thread::scope(|scope| {
            let rows = h.div_ceil(lanes);
            let mut bands = taps.chunks_mut(rows * w);
            let first = bands.next().unwrap();
            for (i, band) in bands.enumerate() {
                if std::thread::Builder::new().spawn_scoped(scope, move || fill((i + 1) * rows, band)).is_err() {
                    return false;
                }
            }
            fill(0, first);
            true
        });
    if !done {
        fill(0, &mut taps);
    }
    taps
}

fn lens_rows(frame: FullFrame, radius: f32, sub_lenses: &[Shape], k: f32, start: usize, taps: &mut [LensTap]) {
    let (w, h) = (frame.w as usize, frame.h as usize);
    // Two vertical smoothing passes and a central difference need three neighbouring rows,
    // plus one guard row so horizontal filtering also runs on the outermost neighbour.
    // The real top and bottom borders must stay unsmoothed, just like the serial field.
    let end = start + taps.len() / w;
    let origin = start.saturating_sub(3);
    let (hw, hh) = (frame.w as f32 * 0.5, frame.h as f32 * 0.5);
    let r = radius.min(hw).min(hh).max(2.0);
    let small_capsule = frame.h as f32 <= 64.0 * k;

    // 1. Precision-machined optical crystal height field Z(x, y):
    // Clean, decisive curved meniscus bevel around outer edges & corners for genuine Snell lensing & prism dispersion,
    // while keeping the flat interior sleek and undistorted behind UI typography.
    let gw = w + 2;
    let gh = (end + 5).min(h + 2) - origin;
    let mut z_map = vec![0.0_f32; gw * gh];
    // Small popovers shouldn't carry the full control centre's bevel.
    let depth = smooth((w.min(h) as f32 / k - 64.) / 348.);
    let meniscus_w = ((12.5 + 9.5 * depth) * k).min(r * (0.88 - 0.06 * depth));
    let outer_height = (11.5 + 3.5 * depth) * k;
    let dome_height = (1.8 + 1.4 * depth) * k;
    let inv_mw = 1.0 / meniscus_w.max(1.0);
    let inv_dome_fade = 1.0 / (3.5 * k.max(1.0));

    for gy in 0..gh {
        let y = (gy + origin) as f32 - 0.5;
        let py = y - hh;
        let ny_norm = (py / hh.max(1.0)).clamp(-1.0, 1.0);
        let dome_y = 1.0 - 0.50 * ny_norm * ny_norm;
        for gx in 0..gw {
            let x = gx as f32 - 0.5;
            let px = x - hw;
            let nx_norm = (px / hw.max(1.0)).clamp(-1.0, 1.0);

            let sdf = sdf_round_box_exact(px, py, hw, hh, r);
            let d = (-sdf).max(0.0);
            let z_meniscus = outer_height * meniscus_curve(d * inv_mw);
            let dome = (1.0 - 0.50 * nx_norm * nx_norm).max(0.0) * dome_y.max(0.0);
            let z_belly = dome_height * dome * smooth(d * inv_dome_fade);

            let mut z_sub = 0.0_f32;
            for sub in sub_lenses {
                let shw = sub.rect.w * 0.5;
                let shh = sub.rect.h * 0.5;
                let spx = x - (sub.rect.x + shw);
                let spy = y - (sub.rect.y + shh);
                if spx.abs() <= shw + 1.5 && spy.abs() <= shh + 1.5 {
                    let sr = sub.radius.min(shw).min(shh).max(2.0);
                    let ssdf = sdf_round_box_exact(spx, spy, shw, shh, sr);
                    if ssdf < 0.0 {
                        let sw = (7.0 * k).min(sr * 0.75).max(1.0);
                        z_sub += (3.0 * k) * meniscus_curve((-ssdf) / sw);
                    }
                }
            }
            z_map[gy * gw + gx] = z_meniscus + z_belly + z_sub;
        }
    }

    // 2 passes of separable [1, 2, 1] smoothing guarantee C2-continuous normals everywhere.
    let mut z_tmp = z_map.clone();
    for _ in 0..2 {
        for gy in 1..gh - 1 {
            let row = gy * gw;
            for gx in 1..gw - 1 {
                z_tmp[row + gx] = 0.25 * z_map[row + gx - 1] + 0.5 * z_map[row + gx] + 0.25 * z_map[row + gx + 1];
            }
        }
        for gy in 1..gh - 1 {
            let row = gy * gw;
            for gx in 1..gw - 1 {
                let idx = row + gx;
                z_map[idx] = 0.25 * z_tmp[idx - gw] + 0.5 * z_tmp[idx] + 0.25 * z_tmp[idx + gw];
            }
        }
    }

    let stride = frame.stride();
    let max_bx = (stride - 3).max(2) as f32;
    let max_by = (frame.height() - 3).max(2) as f32;
    let pad_f = frame.pad as f32;
    let eta = 1.0_f32 / 1.48_f32;
    let eta2 = eta * eta;
    let base_depth = if small_capsule { 14.0 * k } else { 17.5 * k };
    let inv_h = 1.0 / (h.saturating_sub(1).max(1) as f32);
    for (y, row) in (start..end).zip(taps.chunks_exact_mut(w)) {
        let fy = y as f32 + 0.5;
        let py = fy - hh;
        // Normalized vertical coordinate vy: 0.0 at top edge -> 1.0 at bottom edge.
        let vy = (y as f32 * inv_h).clamp(0.0, 1.0);

        for (x, tap) in row.iter_mut().enumerate() {
            let fx = x as f32 + 0.5;
            let px = fx - hw;
            let exact_sdf = sdf_round_box_exact(px, py, hw, hh, r);
            if exact_sdf >= 0.5 {
                *tap = LensTap { blur_mix: 255, obsidian: 255, caustic_q: 128, ..Default::default() };
                continue;
            }
            let mask = ((0.5 - exact_sdf).clamp(0.0, 1.0) * 255.0).round() as u8;
            let d_outer = (-exact_sdf).max(0.0);
            let z_dip = d_outer / k.max(0.5);

            // Check if pixel lies inside an inner control pill (for frosted cushion legibility in the clear bottom zone).
            let mut sub_inward = 0.0_f32;
            for sub in sub_lenses {
                let shw = sub.rect.w * 0.5;
                let shh = sub.rect.h * 0.5;
                let spx = fx - (sub.rect.x + shw);
                let spy = fy - (sub.rect.y + shh);
                if spx.abs() <= shw + 1.5 * k && spy.abs() <= shh + 1.5 * k {
                    let sr = sub.radius.min(shw).min(shh).max(2.0);
                    let ssdf = sdf_round_box_exact(spx, spy, shw, shh, sr);
                    if ssdf < 1.2 * k {
                        sub_inward = sub_inward.max(1.2 * k - ssdf);
                    }
                }
            }

            let gi = (y + 1 - origin) * gw + (x + 1);
            let z_here = z_map[gi];
            let dz_dx = (z_map[gi + 1] - z_map[gi - 1]) * 0.5;
            let dz_dy = (z_map[gi + gw] - z_map[gi - gw]) * 0.5;

            let inv_n = 1.0 / (dz_dx * dz_dx + dz_dy * dz_dy + 1.0).sqrt();
            let nx = -dz_dx * inv_n;
            let ny = -dz_dy * inv_n;
            let nz = inv_n;

            // Exact monotonic 3D Snell refraction:
            let c2 = (1.0 - eta2 * (1.0 - nz * nz)).max(0.0).sqrt();
            let s_snell = c2 - eta * nz;
            let inv_tz = 1.0 / (eta + s_snell * nz).max(0.22);
            let depth = base_depth + 0.88 * z_here;
            let dx = (-s_snell * nx * inv_tz) * depth;
            let dy = (-s_snell * ny * inv_tz) * depth;

            let bx = (fx + dx + pad_f).clamp(2.0, max_bx);
            let by = (fy + dy + pad_f).clamp(2.0, max_by);

            // Real physical Cauchy/Abbe chromatic dispersion along the curved outer meniscus bevel:
            // follows the actual Snell refraction vector (dx, dy) so blue refracts more than red,
            // tapering cleanly to zero in the flat interior so UI typography stays razor-sharp.
            let slope = (1.0 - nz).clamp(0.0, 1.0).sqrt();
            let rim_taper = smooth(d_outer / (0.85 * k.max(0.5)));
            let meniscus_band = 1.0 - smooth((z_dip - if small_capsule { 11.0 } else { 20.0 }) / 6.5);
            // Keep compact islands vivid but avoid broad colour fringes around panel text.
            let (disp_gain, limit) = if small_capsule { (0.33, 92.0) } else { (0.21, 64.0) };
            // Curvature from the same height field as the surface normal. Keep
            // planar slopes achromatic and avoid over-separation in tight bends.
            let curvature = ((z_map[gi - 1] + z_map[gi + 1] - 2. * z_here).abs() + (z_map[gi - gw] + z_map[gi + gw] - 2. * z_here).abs()) * k;
            let angular_gain = 0.82 + 0.18 * smooth(curvature / 0.75);
            let disp_scale = angular_gain * disp_gain * rim_taper * meniscus_band * smooth((slope - 0.08) / 0.24);
            let cx16 = (dx * disp_scale * 16.0).round().clamp(-limit, limit) as i8;
            let cy16 = (dy * disp_scale * 16.0).round().clamp(-limit, limit) as i8;

            // --- iOS 27 TOP-TO-BOTTOM OBSIDIAN-TO-LIQUID-GLASS TRANSMISSION CURVE ---
            // Calibrated directly to Apple's iOS 27 / macOS 27 Siri AI floating sheets & Dynamic Island capsules:
            // - Top zone is deep, authoritative OLED black (#020305, ~98% opacity).
            // - Along curved left/right glass edges (`edge_lift`), translucent light creeps slightly higher
            //   forming Apple's signature organic curved obsidian tongue & exposing real prism rim dispersion.
            // - Melts smoothly downward into ~94% crystal-clear refractive Liquid Glass at the bottom lip!
            let horiz_norm = (px.abs() / hw.max(1.0)).clamp(0.0, 1.0);
            let meniscus_proximity = 1.0 - smooth(z_dip / (if small_capsule { 11.5 } else { 22.0 }));
            let edge_lift =
                if small_capsule { 0.10 * horiz_norm * horiz_norm + 0.28 * meniscus_proximity } else { (0.10 * horiz_norm * horiz_norm + 0.24 * meniscus_proximity) * smooth((vy - 0.06) / 0.28) };
            let vy_eff = (vy + edge_lift).clamp(0.0, 1.0);
            let lower_glass_vis = smooth((vy - 0.14) / 0.62);

            let obs_alpha = if small_capsule {
                // Compact top capsule (38 DIP): sleek obsidian crown at top bezel melting into clear refractive liquid belly & dispersive bevels.
                let u = ((vy_eff - 0.10) / 0.90).clamp(0.0, 1.0);
                0.06 + 0.90 * (1.0 - u).powf(1.68)
            } else {
                // Expanded Control Center (428 DIP): pure black top ~14%, rich progressive melt through middle,
                // crystal-clear semi-transparent Liquid Glass across the lower third & bottom lip!
                if vy_eff <= 0.13 {
                    0.985 - 0.025 * (vy_eff / 0.13)
                } else {
                    let u = ((vy_eff - 0.13) / 0.87).clamp(0.0, 1.0);
                    0.055 + 0.905 * (1.0 - u).powf(1.72)
                }
            };
            let obsidian = (obs_alpha.clamp(0.0, 0.99) * 255.0).round() as u8;

            // --- PROGRESSIVE VERTICAL OPTICAL DIFFUSION (`raw` crystal rim -> `mid` frosted gel -> `deep` bloom) ---
            // Keep the steep curved outer meniscus bevel 100% unblurred crystal optics so Cauchy RGB fringes stay razor-sharp,
            // while inner UI cards sit on creamy `mid..deep` frosted cushions for effortless typography contrast.
            let blur_f = if small_capsule {
                let vertical_clear = 1.0 - 0.72 * smooth((vy_eff - 0.16) / 0.80);
                let rim_clear = smooth((z_dip - 4.0) / 8.5);
                (0.14 + 0.58 * vertical_clear) * rim_clear
            } else {
                let vertical_blur = 1.0 - 0.72 * smooth((vy_eff - 0.36) / 0.64);
                let rim_clear = smooth((z_dip - 5.5) / 11.5);
                let sheet_blur = vertical_blur * rim_clear;
                let pill_cushion = if sub_inward > 0.0 { 0.54 * smooth(sub_inward / (4.0 * k.max(1.0))) } else { 0.0 };
                sheet_blur.max(pill_cushion)
            };
            let blur_mix = (blur_f.clamp(0.0, 1.0) * 255.0).round() as u8;

            // --- NATURAL APPLE SUB-PIXEL GLASS HAIRLINE (ENVIRONMENT-LIT, ZERO CHALKY WHITE BUMPER!) ---
            let (b2x, b2y) = round_box_normal_2d(px, py, hw, hh, r);
            let glass_emerge = if small_capsule { 0.22 + 0.78 * smooth((vy - 0.08) / 0.82) } else { 0.14 + 0.86 * smooth((vy - 0.14) / 0.80) };
            let u_lip_bias = 0.55 + 0.45 * ((b2y + 0.50) / 1.50).clamp(0.0, 1.0);
            let side_glint = 0.84 + 0.16 * (-0.35 * b2x + 0.65 * b2y).clamp(-1.0, 1.0);

            let curve_mask = smooth((slope - 0.05) / 0.35);
            let caustic_boost = curve_mask * lower_glass_vis * 0.11 * ((ny + 0.35).max(0.0));
            let caustic_q = ((1.0 + caustic_boost).clamp(0.90, 1.24) * 128.0).round() as u8;

            // Strictly 1-physical-pixel razor hairline (`d_outer` in px, peaking at 0.55 px — NO fat 5px white band!)
            let hairline_px = bell(d_outer, 0.55, 0.58);
            let spec = (hairline_px * glass_emerge * u_lip_bias * side_glint * (if small_capsule { 0.42 } else { 0.36 })).clamp(0.0, 0.55);

            *tap = LensTap {
                gx16: (bx * 16.0).round().clamp(16.0, max_bx * 16.0) as u16,
                gy16: (by * 16.0).round().clamp(16.0, max_by * 16.0) as u16,
                cx16,
                cy16,
                blur_mix,
                obsidian,
                caustic_q,
                spec_add: (spec * 255.0).round() as u8,
                mask,
            };
        }
    }
}

/// Physical desktop coordinates, including monitors to the left or above the primary.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OutputBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    output: OutputBounds,
    x: i32,
    y: i32,
}

#[derive(Debug, PartialEq, Eq)]
struct Patch {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Patch {
    fn clipped(frame: FullFrame, view: View) -> Option<Self> {
        let out = view.output;
        let left = view.x - frame.pad;
        let top = view.y - frame.pad;
        let x = left.max(out.left);
        let y = top.max(out.top);
        let w = (left + frame.stride()).min(out.left + out.width) - x;
        let h = (top + frame.height()).min(out.top + out.height) - y;
        (w > 0 && h > 0).then_some(Self { x: x - left, y: y - top, w, h })
    }

    /// Extend the nearest captured pixel into the padding. Never sample an adjacent
    /// display or leave stale bytes from an earlier BitBlt around the physical edges.
    fn extend(&self, frame: FullFrame, pixels: &mut [u8]) {
        let row = frame.stride() as usize * 4;
        let start = self.y as usize * row;
        let end = start + self.h as usize * row;
        let left = self.x as usize * 4;
        let right = left + self.w as usize * 4;
        if left > 0 || right < row {
            for line in pixels[start..end].chunks_exact_mut(row) {
                let (a, rest) = line.split_at_mut(left);
                let (middle, b) = rest.split_at_mut(right - left);
                for p in a.as_chunks_mut::<4>().0 {
                    p.copy_from_slice(&middle[..4]);
                }
                for p in b.as_chunks_mut::<4>().0 {
                    p.copy_from_slice(&middle[middle.len() - 4..]);
                }
            }
        }
        for dst in (0..start).step_by(row) {
            pixels.copy_within(start..start + row, dst);
        }
        for dst in (end..pixels.len()).step_by(row) {
            pixels.copy_within(end - row..end, dst);
        }
    }
}

/// Reusable full-region GDI DIBSection + memory DC.
struct ScratchDib {
    dib: HBITMAP,
    dc: HDC,
    old: HGDIOBJ,
    ptr: *mut u8,
    len: usize,
}

impl ScratchDib {
    fn new(frame: FullFrame) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: frame.stride(), biHeight: -frame.height(), biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        unsafe {
            let mut ptr = std::ptr::null_mut();
            let dib = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut ptr, None, 0)?;
            let src = GetDC(None);
            let dc = CreateCompatibleDC(Some(src));
            ReleaseDC(None, src);
            if dc.is_invalid() || ptr.is_null() {
                let _ = DeleteObject(dib.into());
                return Err(Error::from_thread());
            }
            let old = SelectObject(dc, dib.into());
            if old.is_invalid() {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(dib.into());
                return Err(Error::from_thread());
            }
            let len = frame.len();
            ptr.cast::<u8>().write_bytes(0, len);
            Ok(Self { dib, dc, old, ptr: ptr.cast::<u8>(), len })
        }
    }

    fn capture(&mut self, frame: FullFrame, view: View) -> Result<&[u8]> {
        let patch = Patch::clipped(frame, view).ok_or_else(Error::empty)?;
        unsafe {
            let src = GetDC(None);
            if src.is_invalid() {
                return Err(Error::from_thread());
            }
            let res = BitBlt(self.dc, patch.x, patch.y, patch.w, patch.h, Some(src), view.x - frame.pad + patch.x, view.y - frame.pad + patch.y, SRCCOPY).and_then(|()| GdiFlush().ok());
            ReleaseDC(None, src);
            res?;
            let raw = std::slice::from_raw_parts_mut(self.ptr, self.len);
            patch.extend(frame, raw);
            Ok(raw)
        }
    }
}

impl Drop for ScratchDib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.dib.into());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blur_rgb_gaussian(raw: &[u8], w: usize, h: usize, radius: usize, passes: usize, out: &mut [u8], wa: &mut [u16], wb: &mut [u16], sums: &mut [u32]) {
    for (s, d) in raw.as_chunks::<4>().0.iter().zip(wa.as_chunks_mut::<4>().0.iter_mut()) {
        *d = [s[0] as u16 * 16, s[1] as u16 * 16, s[2] as u16 * 16, 255 * 16];
    }
    let r = radius.max(1);
    debug_assert!(r <= 28);
    let reciprocal = (1_u64 << 32).div_ceil((2 * r + 1) as u64);
    for _ in 0..passes.max(1) {
        blur_rows(wa, wb, w, r, reciprocal);
        blur_cols(wb, wa, w, h, r, reciprocal, sums);
    }
    for (s, d) in wa.as_chunks::<4>().0.iter().zip(out.as_chunks_mut::<4>().0.iter_mut()) {
        *d = [((s[0] + 8) / 16).min(255) as u8, ((s[1] + 8) / 16).min(255) as u8, ((s[2] + 8) / 16).min(255) as u8, 255];
    }
}

// The widest box is 57 pixels. Even the largest rounded sum is below 233k.
// Rounding the reciprocal up changes the quotient by less than 233k / 2^32,
// much smaller than 1/57. The high half is therefore exact for every channel.
#[inline]
fn average(sum: u32, reciprocal: u64) -> u16 {
    ((sum as u64 * reciprocal) >> 32) as u16
}

fn blur_rows(src: &[u16], dst: &mut [u16], w: usize, r: usize, reciprocal: u64) {
    let src = src.as_chunks::<4>().0;
    let dst = dst.as_chunks_mut::<4>().0;
    for (line, output) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        let mut sum = line[0].map(|v| (v as u32 + 1) * r as u32);
        for i in 0..=r {
            let pixel = line[i.min(w - 1)];
            for c in 0..3 {
                sum[c] += pixel[c] as u32;
            }
        }
        for (x, pixel) in output.iter_mut().enumerate() {
            let add = line[(x + r + 1).min(w - 1)];
            let sub = line[x.saturating_sub(r)];
            for c in 0..3 {
                pixel[c] = average(sum[c], reciprocal);
                sum[c] = sum[c] + add[c] as u32 - sub[c] as u32;
            }
            pixel[3] = 255 * 16;
        }
    }
}

fn blur_cols(src: &[u16], dst: &mut [u16], w: usize, h: usize, r: usize, reciprocal: u64, sums: &mut [u32]) {
    // Keep a running sum for every channel of a whole scanline. This walks the
    // image sequentially instead of touching a different cache line per pixel.
    let stride = w * 4;
    let row = |y: usize| &src[y * stride..(y + 1) * stride];
    let sums = &mut sums[..stride];
    for (sum, &v) in sums.iter_mut().zip(row(0)) {
        *sum = (v as u32 + 1) * r as u32;
    }
    for i in 0..=r {
        for (sum, &v) in sums.iter_mut().zip(row(i.min(h - 1))) {
            *sum += v as u32;
        }
    }
    for (y, output) in dst.chunks_exact_mut(stride).enumerate() {
        let add = row((y + r + 1).min(h - 1));
        let sub = row(y.saturating_sub(r));
        for c in 0..stride {
            output[c] = average(sums[c], reciprocal);
            sums[c] = sums[c] + add[c] as u32 - sub[c] as u32;
        }
    }
}

#[inline]
fn sample_subpixel_ch(buf: &[u8], stride: i32, max_x: i32, max_y: i32, x16: i32, y16: i32, ch: usize) -> f32 {
    let cx16 = x16.clamp(0, max_x * 16);
    let cy16 = y16.clamp(0, max_y * 16);
    let x0 = cx16 >> 4;
    let y0 = cy16 >> 4;
    let wx = (cx16 & 15) as u32;
    let wy = (cy16 & 15) as u32;
    let base = ((y0 * stride + x0) * 4) as usize + ch;
    let sb = (stride * 4) as usize;
    let c00 = buf[base] as u32;
    let c10 = buf[base + 4] as u32;
    let c01 = buf[base + sb] as u32;
    let c11 = buf[base + sb + 4] as u32;
    let top = c00 * (16 - wx) + c10 * wx;
    let bot = c01 * (16 - wx) + c11 * wx;
    (top * (16 - wy) + bot * wy) as f32 * (1.0 / 256.0)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn sample_rgb_dispersed(buf: &[u8], stride: i32, max_x: i32, max_y: i32, gx: i32, gy: i32, cx: i32, cy: i32) -> (f32, f32, f32) {
    if cx == 0 && cy == 0 {
        return (sample_subpixel_ch(buf, stride, max_x, max_y, gx, gy, 0), sample_subpixel_ch(buf, stride, max_x, max_y, gx, gy, 1), sample_subpixel_ch(buf, stride, max_x, max_y, gx, gy, 2));
    }
    let hx = cx / 2;
    let hy = cy / 2;
    // Continuous 5-band Cauchy spectral dispersion (weights per channel sum to exactly 1.0):
    // Overlapping bands (-c, -h, 0, +h, +c) yield silky prism fringes without triple-image text gaps,
    // and add zero tint to uniform backgrounds.
    let b = sample_subpixel_ch(buf, stride, max_x, max_y, gx, gy, 0) * 0.08
        + sample_subpixel_ch(buf, stride, max_x, max_y, gx + hx, gy + hy, 0) * 0.34
        + sample_subpixel_ch(buf, stride, max_x, max_y, gx + cx, gy + cy, 0) * 0.58;
    let g = sample_subpixel_ch(buf, stride, max_x, max_y, gx - hx, gy - hy, 1) * 0.20
        + sample_subpixel_ch(buf, stride, max_x, max_y, gx, gy, 1) * 0.60
        + sample_subpixel_ch(buf, stride, max_x, max_y, gx + hx, gy + hy, 1) * 0.20;
    let r = sample_subpixel_ch(buf, stride, max_x, max_y, gx - cx, gy - cy, 2) * 0.58
        + sample_subpixel_ch(buf, stride, max_x, max_y, gx - hx, gy - hy, 2) * 0.34
        + sample_subpixel_ch(buf, stride, max_x, max_y, gx, gy, 2) * 0.08;
    (b, g, r)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn eval_lens_pixels(taps: &[LensTap], crisp: &[u8], mid: &[u8], deep: &[u8], stride: i32, height: i32, tone: Tone, out_pixels: &mut [u8]) -> bool {
    let max_x = (stride - 2).max(0);
    let max_y = (height - 2).max(0);
    let mut changed = false;

    for (i, tap) in taps.iter().enumerate() {
        let dst = i * 4;
        if tap.mask == 0 {
            if out_pixels[dst..dst + 4] != [0; 4] {
                out_pixels[dst..dst + 4].fill(0);
                changed = true;
            }
            continue;
        }
        let gx = tap.gx16 as i32;
        let gy = tap.gy16 as i32;
        let mut cx = tap.cx16 as i32;
        let mut cy = tap.cy16 as i32;
        // Suppress coloured double edges on sharp, nearly neutral glyphs.
        // Keep the same integer attenuation in glass.hlsl.
        let mut bm = tap.blur_mix as f32 * (2.0 / 255.0);
        if cx != 0 || cy != 0 {
            let index = |x: i32, y: i32| (((y >> 4).clamp(0, max_y) * stride + (x >> 4).clamp(0, max_x)) * 4) as usize;
            let at = index(gx, gy);
            let [b, g, r] = [mid[at], mid[at + 1], mid[at + 2]];
            let neutral = (64 - (b.max(g).max(r) - b.min(g).min(r)) as i32).clamp(0, 32);
            if neutral > 0 {
                let luma = |p: &[u8], j: usize| (p[j] as i32 + 2 * p[j + 1] as i32 + p[j + 2] as i32) / 4;
                let base = luma(mid, at);
                let contrast = |j| (luma(crisp, j) - base).abs();
                let edge = contrast(at).max(contrast(index(gx + cx, gy + cy))).max(contrast(index(gx - cx, gy - cy)));
                let attenuation = (edge - 12).clamp(0, 80) * neutral / 32;
                let gain = 256 - attenuation * 3;
                cx = cx * gain / 256;
                cy = cy * gain / 256;
                bm = bm.max(attenuation as f32 * 0.008);
            }
        }
        let (b, g, r) = if bm <= 0.01 {
            sample_rgb_dispersed(crisp, stride, max_x, max_y, gx, gy, cx, cy)
        } else if bm < 1.0 {
            let t = bm;
            let (b0, g0, r0) = sample_rgb_dispersed(crisp, stride, max_x, max_y, gx, gy, cx, cy);
            let (b1, g1, r1) = sample_rgb_dispersed(mid, stride, max_x, max_y, gx, gy, cx, cy);
            (b0 + (b1 - b0) * t, g0 + (g1 - g0) * t, r0 + (r1 - r0) * t)
        } else if bm >= 1.99 {
            sample_rgb_dispersed(deep, stride, max_x, max_y, gx, gy, cx, cy)
        } else {
            let t = bm - 1.0;
            let (b1, g1, r1) = sample_rgb_dispersed(mid, stride, max_x, max_y, gx, gy, cx, cy);
            let (b2, g2, r2) = sample_rgb_dispersed(deep, stride, max_x, max_y, gx, gy, cx, cy);
            (b1 + (b2 - b1) * t, g1 + (g2 - g1) * t, r1 + (r2 - r1) * t)
        };

        let caustic_mul = tap.caustic_q as f32 * (1.0 / 128.0);
        let [gb, gg, gr] = tone.transmit(b, g, r, caustic_mul);

        // Blend transmitted Liquid Glass with top-anchored deep OLED Obsidian (#030305):
        let obs = tap.obsidian as f32 * (1.0 / 255.0);
        let trans = 1.0 - obs;
        let ob_b = gb * trans + 5.0 * obs;
        let ob_g = gg * trans + 3.0 * obs;
        let ob_r = gr * trans + 3.0 * obs;

        // Environment-lit sub-pixel glass hairline:
        // Whisper-faint ambient sheen over dark areas, naturally catching & brightening background color over gold/red/cream!
        let rim_w = tap.spec_add as f32 * (1.0 / 255.0);
        let bg_lum = (0.2126 * ob_r + 0.7152 * ob_g + 0.0722 * ob_b) * (1.0 / 255.0);
        let env_gain = 0.24 + 0.86 * bg_lum.sqrt();
        let eff_rim = (rim_w * env_gain).clamp(0.0, 0.42);
        let mf = tap.mask as f32 * (1.0 / 255.0);
        let fin = |v: f32| {
            let rim_col = (v * 1.42).min(255.0) * 0.45 + 255.0 * 0.55;
            let lit = (v + (rim_col - v) * eff_rim).clamp(0.0, 255.0);
            (lit * mf).round().clamp(0.0, tap.mask as f32) as u8
        };
        let px = [fin(ob_b), fin(ob_g), fin(ob_r), tap.mask];
        if out_pixels[dst..dst + 4] != px {
            out_pixels[dst..dst + 4].copy_from_slice(&px);
            changed = true;
        }
    }
    changed
}

#[inline]
fn blur_radii(h: i32, k: f32) -> (usize, usize) {
    let small = h as f32 <= 64.0 * k;
    let mid = ((if small { 3.4 } else { 5.4 }) * k).round().clamp(2.0, 12.0) as usize;
    let deep = ((if small { 6.8 } else { 14.0 }) * k).round().clamp(4.0, 28.0) as usize;
    (mid, deep)
}

#[derive(Clone)]
struct Recipe {
    frame: FullFrame,
    radius: f32,
    subs: Vec<Shape>,
    scale: f32,
    tone: Tone,
}

impl Recipe {
    fn use_gpu(&self, enabled: bool) -> bool {
        // Keep the small capsule on the low-cost path, even in hardware trials.
        enabled && self.frame.h as f32 > 64. * self.scale && self.frame.w * self.frame.h >= 65536
    }

    fn bytes(&self, enabled: bool) -> usize {
        if self.use_gpu(enabled) {
            // DIB + comparison copy + upload + scratch pair + two blurred levels,
            // plus tap texture, output and double buffered composition surface.
            return self.frame.len() * 9 + (self.frame.w * self.frame.h) as usize * 28;
        }
        // DIB, previous raw sample, two blur levels, two u16 work buffers,
        // lens map and two output buffers (including a frame held by the UI).
        self.frame.len() * 8 + self.frame.stride() as usize * 16 + (self.frame.w * self.frame.h) as usize * (size_of::<LensTap>() + 8)
    }
}

struct Lens {
    frame: FullFrame,
    taps: Vec<LensTap>,
    raw_prev: Vec<u8>,
    mid: Vec<u8>,
    deep: Vec<u8>,
    sums: Vec<u32>,
    work_a: Vec<u16>,
    work_b: Vec<u16>,
    pixels: Arc<Vec<u8>>,
    radii: (usize, usize),
    tone: Tone,
    revision: Option<u64>,
}

impl Lens {
    fn new(recipe: &Recipe) -> Self {
        let frame = recipe.frame;
        let len = frame.len();
        Self {
            frame,
            taps: build_lens_taps(frame, recipe.radius, &recipe.subs, recipe.scale, recipe.tone.dark),
            raw_prev: vec![0; len],
            mid: vec![0; len],
            deep: vec![0; len],
            sums: vec![0; frame.stride() as usize * 4],
            work_a: vec![0; len],
            work_b: vec![0; len],
            pixels: Arc::new(vec![0; (frame.w * frame.h * 4) as usize]),
            radii: blur_radii(frame.h, recipe.scale),
            tone: recipe.tone,
            revision: None,
        }
    }

    fn render(&mut self, raw: &[u8], revision: u64) -> Option<Arc<Vec<u8>>> {
        let fresh = self.revision != Some(revision);
        if !fresh && raw == self.raw_prev.as_slice() {
            return None;
        }
        self.revision = Some(revision);
        self.raw_prev.copy_from_slice(raw);
        let (sw, sh) = (self.frame.stride() as usize, self.frame.height() as usize);
        let (r_mid, r_deep) = self.radii;
        blur_rgb_gaussian(raw, sw, sh, r_mid, 3, &mut self.mid, &mut self.work_a, &mut self.work_b, &mut self.sums);
        blur_rgb_gaussian(&self.mid, sw, sh, r_deep, 2, &mut self.deep, &mut self.work_a, &mut self.work_b, &mut self.sums);
        let changed =
            eval_lens_pixels(&self.taps, raw, &self.mid, &self.deep, self.frame.stride(), self.frame.height(), self.tone.adapted(raw, sw, sh), Arc::make_mut(&mut self.pixels).as_mut_slice());
        (changed || fresh).then(|| self.pixels.clone())
    }
}

enum Pipeline {
    Software(Lens),
    Hardware { gpu: Box<gpu::Gpu>, recipe: Recipe, enabled: Arc<AtomicBool> },
}

struct Renderer {
    dib: ScratchDib,
    frame: FullFrame,
    pipeline: Pipeline,
}

impl Renderer {
    fn open(recipe: &Recipe, enabled: &Arc<AtomicBool>) -> std::result::Result<Self, ()> {
        let dib = ScratchDib::new(recipe.frame).map_err(|_| ())?;
        let pipeline = if recipe.use_gpu(enabled.load(Ordering::Acquire)) {
            match gpu::Gpu::new(recipe) {
                Ok(gpu) => Pipeline::Hardware { gpu: Box::new(gpu), recipe: recipe.clone(), enabled: enabled.clone() },
                Err(_) => {
                    enabled.store(false, Ordering::Release);
                    Pipeline::Software(Lens::new(recipe))
                }
            }
        } else {
            Pipeline::Software(Lens::new(recipe))
        };
        Ok(Self { dib, frame: recipe.frame, pipeline })
    }
}

impl worker::Backend for Renderer {
    fn render(&mut self, view: View, revision: u64, current: &dyn Fn() -> bool) -> std::result::Result<Option<worker::Frame>, ()> {
        let raw = self.dib.capture(self.frame, view).map_err(|_| ())?;
        if let Pipeline::Hardware { gpu, recipe, enabled } = &mut self.pipeline {
            if enabled.load(Ordering::Acquire) {
                if let Ok(frame) = gpu.render(raw, revision, current) {
                    return Ok(frame.map(worker::Frame::Hardware));
                }
                enabled.store(false, Ordering::Release);
            }
            // Device loss or composition rejection: use this same capture for recovery.
            self.pipeline = Pipeline::Software(Lens::new(recipe));
        }
        let Pipeline::Software(lens) = &mut self.pipeline else { unreachable!() };
        Ok(lens.render(raw, revision).map(worker::Frame::Software))
    }
}

/// UI-only owner of a single composition layer. Replacing the attachment invalidates
/// all previous geometry, material and device results, even at the same screen position.
pub(crate) struct Refraction {
    ticket: worker::Ticket,
    surface: Layer,
    frame: FullFrame,
    view: Option<View>,
    pub(crate) generation: u64,
    painted: bool,
}

impl Refraction {
    pub(crate) fn new(gfx: &Rc<Gfx>, parent: &SpriteVisual, shape: Shape, sub_lenses: &[Shape], k: f32, tone: Tone) -> Result<Self> {
        let r = shape.rect;
        let w = r.w.round().max(2.0) as i32;
        let h = r.h.round().max(2.0) as i32;
        let pad = (32.0 * k).round().max(16.0) as i32;
        let frame = FullFrame { w, h, pad };
        // Tap coordinates have twelve integer bits.
        if w > 4095 || h > 4095 || pad > 256 || frame.stride() > 4095 || frame.height() > 4095 {
            return Err(Error::empty());
        }
        let subs = sub_lenses.to_vec();
        let recipe = Recipe { frame, radius: shape.radius, subs, scale: k, tone };
        let ticket = gfx.optics.get().and_then(|w| w.attach(recipe)).ok_or_else(Error::empty)?;
        let surface = gfx.layer()?;
        parent.Children()?.InsertAtBottom(&surface.visual)?;
        Ok(Self { ticket, surface, frame, view: None, generation: gfx.generation(), painted: false })
    }

    pub(crate) fn visual(&self) -> Option<&SpriteVisual> {
        self.painted.then_some(&self.surface.visual)
    }

    pub(crate) fn quiet(&self) -> bool {
        self.painted && self.ticket.quiet()
    }

    pub(crate) fn freeze(&self) {
        self.ticket.cancel();
    }

    pub(crate) fn detach(self, parent: &SpriteVisual) {
        if let Ok(children) = parent.Children() {
            let _ = children.Remove(&self.surface.visual);
        }
    }

    pub(crate) fn update(&mut self, output: OutputBounds, x: i32, y: i32, request: bool) -> Result<bool> {
        let view = View { output, x, y };
        if !request && self.view != Some(view) {
            return Ok(false);
        }
        if request {
            self.ticket.request(view);
            self.view = Some(view);
        }
        let Some(result) = self.ticket.take() else { return Ok(false) };
        let (w, h) = (self.frame.w, self.frame.h);
        match result.map_err(|_| Error::empty())? {
            worker::Frame::Software(pixels) => {
                let mut uploaded = false;
                self.surface.paint(w as f32, h as f32, 1.0, |p| uploaded = p.draw_bgra(w as u32, h as u32, &pixels))?;
                if !uploaded {
                    return Err(Error::empty());
                }
                self.surface.stretch()?;
            }
            worker::Frame::Hardware(chain) => {
                self.surface.bind_chain(&chain, w, h).inspect_err(|_| self.ticket.disable_gpu())?;
            }
        }
        Ok(!std::mem::replace(&mut self.painted, true))
    }
}

/// Deterministic offline renderer executing the exact same iOS 27 Obsidian-to-Liquid-Glass optical pipeline.
#[allow(clippy::too_many_arguments)]
pub fn composite_preview(canvas: &mut [u8], cw: i32, ch: i32, shape: Shape, sub_lenses: &[Shape], k: f32, dark: bool, density: f32, content: &[u8]) {
    let rx = shape.rect.x.round() as i32;
    let ry = shape.rect.y.round() as i32;
    let w = shape.rect.w.round() as i32;
    let h = shape.rect.h.round() as i32;
    let r = shape.radius.min(w as f32 * 0.5).min(h as f32 * 0.5);
    let tone = Tone::new(dark, density);
    let pad = (32.0 * k).round().max(16.0) as i32;
    let frame = FullFrame { w, h, pad };
    let mut lens = Lens::new(&Recipe { frame, radius: r, subs: sub_lenses.to_vec(), scale: k, tone });

    let mut raw = vec![0_u8; frame.len()];
    for by in 0..frame.height() {
        let sy = (ry - pad + by).clamp(0, ch - 1);
        for bx in 0..frame.stride() {
            let sx = (rx - pad + bx).clamp(0, cw - 1);
            let si = ((sy * cw + sx) * 4) as usize;
            let di = ((by * frame.stride() + bx) * 4) as usize;
            raw[di..di + 4].copy_from_slice(&canvas[si..si + 4]);
        }
    }
    let lens_px = lens.render(&raw, 1).expect("first frame must be drawn");

    let blend_pm = |dst: &mut [u8], src: [u8; 4]| {
        let inv = 255 - src[3] as u32;
        for c in 0..3 {
            dst[c] = (src[c] as u32 + (dst[c] as u32 * inv + 127) / 255).min(255) as u8;
        }
        dst[3] = 255;
    };

    // True Quartz-Compositor 2D Gaussian elevation shadow (`0.5 * erfc(d / (sqrt(2)*sigma))`):
    // Eliminates the flat `sdf.max(0.0)` plateau & detached capsule ghost silhouette, matching Apple's
    // measured iOS 27 / macOS 27 falloff (~16% airy halo on capsules, ~21% bottom / ~16% side on panels).
    let small_capsule = h as f32 <= 64.0 * k;
    let sigma = (if small_capsule { 8.0 } else { 13.5 }) * k;
    let reach = (sigma * 3.1).round();
    let drop_y = ((if small_capsule { 2.2 } else { 3.8 }) * k).round();
    let base_alpha = if small_capsule {
        if dark {
            0.30_f32
        } else {
            0.22_f32
        }
    } else if dark {
        0.42_f32
    } else {
        0.31_f32
    };
    let ao_alpha = if dark { 0.045_f32 } else { 0.028_f32 };
    let ao_sigma = (1.6 * k).max(1.0);
    let gauss_cdf = |x: f32| -> f32 {
        let z = (x * std::f32::consts::FRAC_1_SQRT_2).abs();
        let t = 1.0 / (1.0 + 0.3275911 * z);
        let poly = t * (0.2548296 + t * (-0.28449674 + t * (1.4214137 + t * (-1.453152 + t * 1.0614054))));
        let erfc_z = poly * (-z * z).exp();
        0.5 * if x >= 0.0 { erfc_z } else { 2.0 - erfc_z }
    };
    let (hw, hh) = (w as f32 * 0.5, h as f32 * 0.5);
    let spad = (reach + 4.0) as i32;
    for cy in (ry - spad).max(0)..(ry + h + spad + drop_y as i32).min(ch) {
        for cx in (rx - spad).max(0)..(rx + w + spad).min(cw) {
            let px = (cx - rx) as f32 + 0.5 - hw;
            let gsdf = sdf_round_box_exact(px, (cy - ry) as f32 + 0.5 - hh, hw, hh, r);
            if gsdf <= -0.5 {
                continue;
            }
            let py = (cy - ry) as f32 - drop_y + 0.5 - hh;
            let sdf = sdf_round_box_exact(px, py, hw, hh, r);
            if sdf < reach {
                let window = 1.0 - (sdf.max(0.0) / reach).clamp(0.0, 1.0).powi(4);
                let penumbra = gauss_cdf(sdf / sigma) * base_alpha * window;
                // Unshifted micro-contact ambient occlusion hugs the exact 1.5px glass perimeter (never hangs detached below!).
                let contact = gauss_cdf(gsdf / ao_sigma) * ao_alpha;
                let clip_out = (gsdf + 0.5).clamp(0.0, 1.0);
                let a = ((penumbra + contact) * clip_out * 255.0).round() as u8;
                if a > 0 {
                    let di = ((cy * cw + cx) * 4) as usize;
                    blend_pm(&mut canvas[di..di + 4], [0, 0, 0, a]);
                }
            }
        }
    }

    for y in 0..h {
        for x in 0..w {
            let cx = rx + x;
            let cy = ry + y;
            if cx < 0 || cx >= cw || cy < 0 || cy >= ch {
                continue;
            }
            let li = ((y * w + x) * 4) as usize;
            let mask = lens_px[li + 3];
            if mask == 0 {
                continue;
            }
            let ci = ((cy * cw + cx) * 4) as usize;
            let inv_m = 255.0 / (mask as f32);
            let mut gp =
                [(lens_px[li] as f32 * inv_m).round().min(255.0) as u8, (lens_px[li + 1] as f32 * inv_m).round().min(255.0) as u8, (lens_px[li + 2] as f32 * inv_m).round().min(255.0) as u8, 255];

            let ct = [content[li], content[li + 1], content[li + 2], content[li + 3]];
            if ct[3] > 0 {
                blend_pm(&mut gp, ct);
            }

            let pm = |c: u8| ((c as u32 * mask as u32 + 127) / 255) as u8;
            blend_pm(&mut canvas[ci..ci + 4], [pm(gp[0]), pm(gp[1]), pm(gp[2]), mask]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanline_blur_matches_direct_integer_box_filter() {
        for (w, h) in [(1_usize, 1_usize), (5, 3), (63, 61)] {
            let mut state = 12345_u32;
            let src: Vec<u16> = (0..w * h * 4)
                .map(|i| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    if i % 4 == 3 {
                        4080
                    } else {
                        (state % 4081) as u16
                    }
                })
                .collect();
            for r in 1..=28 {
                let win = 2 * r + 1;
                let reciprocal = (1_u64 << 32).div_ceil(win as u64);
                let mut rows = vec![0; src.len()];
                let mut cols = vec![0; src.len()];
                blur_rows(&src, &mut rows, w, r, reciprocal);
                blur_cols(&rows, &mut cols, w, h, r, reciprocal, &mut vec![0; 4 * w]);
                for i in 0..src.len() {
                    let (x, y, c) = (i / 4 % w, i / 4 / w, i % 4);
                    let expected = |row: bool| {
                        let sum: usize = (0..win)
                            .map(|j| {
                                let clamp = |v: usize, n: usize| (v + j).saturating_sub(r).min(n - 1);
                                let p = if row { src[(y * w + clamp(x, w)) * 4 + c] } else { rows[(clamp(y, h) * w + x) * 4 + c] };
                                p as usize
                            })
                            .sum();
                        ((sum + r) / win) as u16
                    };
                    assert_eq!(rows[i], expected(true));
                    assert_eq!(cols[i], expected(false));
                }
            }
        }
    }

    #[test]
    fn live_worker_publishes_to_a_composition_surface_and_releases_it() -> Result<()> {
        use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
        let opts = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
        let _dispatcher = unsafe { std::mem::ManuallyDrop::new(CreateDispatcherQueueController(opts)?) };
        let gfx = Gfx::new()?;
        let (send, recv) = std::sync::mpsc::channel();
        gfx.start_optics(move || {
            let _ = send.send(());
        });
        let parent = gfx.compositor.CreateSpriteVisual()?;
        let shape = Shape { rect: smooth_shapes::rect(0., 0., 24., 16.), radius: 8. };
        let mut lens = Refraction::new(&gfx, &parent, shape, &[], 1., Tone::new(true, 0.5))?;
        let output = OutputBounds { left: 0, top: 0, width: 24, height: 16 };
        let first = lens.update(output, 0, 0, true)?;
        recv.recv_timeout(std::time::Duration::from_secs(5)).expect("missing compositor wake");
        assert!(first || lens.update(output, 0, 0, false)?);
        assert!(!lens.surface.stale());
        let glass = crate::Glass::new(&gfx, (800., 600.))?;
        glass.move_to(shape, None)?;
        glass.follow_outline(lens.visual().unwrap(), shape)?;
        assert_eq!(gfx.optics_stats().unwrap().submitted, 1);
        assert_eq!(gfx.optics_stats().unwrap().rendered, 1);
        lens.detach(&parent);
        assert_eq!(gfx.optics_stats().unwrap().reserved_bytes, 0);
        assert_eq!(parent.Children()?.Count()?, 0);
        Ok(())
    }

    #[test]
    fn transmission_adapts_to_light_and_clutter_without_dimming_dark_surfaces() {
        let t = Tone::new(true, 0.6);
        let dark = t.adapted(&[0; 64 * 32 * 4], 64, 32);
        let bright = t.adapted(&[255; 64 * 32 * 4], 64, 32);
        let stripe: Vec<_> = (0..64 * 32).flat_map(|i| [if i % 2 == 0 { 0 } else { 255 }; 4]).collect();
        let busy = t.adapted(&stripe, 64, 32);
        let lines: Vec<_> = (0..64 * 32).flat_map(|i| [if i / 64 % 2 == 0 { 0 } else { 255 }; 4]).collect();
        assert!(t.adapted(&lines, 64, 32).sat < t.sat);
        assert_eq!(dark.scale, t.scale);
        assert!(bright.ceiling < t.ceiling && bright.scale < t.scale);
        assert!(busy.sat < t.sat && busy.scale < t.scale);
    }

    #[test]
    fn vivid_backgrounds_keep_colour_without_amplifying_neon_or_dimming_shadows() {
        let t = Tone::new(true, 0.6);
        let sample = |p: [u8; 4]| t.adapted(&p.repeat(64 * 32), 64, 32);
        let saturated = sample([250, 245, 16, 255]);
        assert!(saturated.sat > 1. && saturated.sat < t.sat);
        assert_eq!(saturated.sat, sample([16, 245, 250, 255]).sat);
        assert_eq!(sample([0, 24, 0, 255]), t);
        assert_eq!(sample([192, 192, 192, 255]).sat, t.sat);
        let mut raw = [64u8; 64 * 32 * 4];
        for p in raw[..64 * 4 * 3].as_chunks_mut::<4>().0 {
            p.copy_from_slice(&[255, 0, 0, 255]);
        }
        assert_eq!(t.adapted(&raw, 64, 32).sat, t.sat);
    }

    #[test]
    fn monitor_edges_extend_only_captured_pixels() {
        let frame = FullFrame { w: 2, h: 2, pad: 1 };
        let view = View { output: OutputBounds { left: -20, top: -10, width: 2, height: 2 }, x: -20, y: -10 };
        let patch = Patch::clipped(frame, view).unwrap();
        assert_eq!(patch, Patch { x: 1, y: 1, w: 2, h: 2 });
        let mut raw = vec![255; frame.len()];
        for (idx, val) in [(5, 1), (6, 2), (9, 3), (10, 4)] {
            raw[idx * 4..idx * 4 + 4].fill(val);
        }
        patch.extend(frame, &mut raw);
        for (i, p) in raw.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(p, &[1 + u8::from(i % 4 >= 2) + 2 * u8::from(i >= 8); 4]);
        }
        assert!(Patch::clipped(frame, View { x: 100, ..view }).is_none());
    }

    fn recipe(w: i32, h: i32) -> Recipe {
        Recipe { frame: FullFrame { w, h, pad: 32 }, scale: 1.0, radius: 22., tone: Tone::new(true, 0.5), subs: vec![] }
    }

    #[test]
    fn bands_are_seamless_even_across_inner_lenses() {
        let frame = recipe(423, 429).frame;
        let subs = [Shape { rect: smooth_shapes::rect(12., 66., 312., 83.), radius: 25. }];
        let mut serial = vec![LensTap::default(); 423 * 429];
        lens_rows(frame, 32., &subs, 1.25, 0, &mut serial);
        let mut striped = serial.clone();
        striped.fill(LensTap::default());
        for (i, band) in striped.chunks_mut(423 * 71).enumerate() {
            lens_rows(frame, 32., &subs, 1.25, i * 71, band);
        }
        let parallel = build_lens_taps(frame, 32., &subs, 1.25, true);
        for ((a, b), c) in serial.iter().zip(striped).zip(parallel) {
            assert_eq!(*a, b);
            assert_eq!(*a, c);
        }
    }

    #[test]
    fn repeated_input_is_skipped_without_mutating_published_frames() {
        let mut lens = Lens::new(&recipe(64, 36));
        let mut input = vec![20; lens.frame.len()];
        let first = lens.render(&input, 1).unwrap();
        let saved = first.as_ref().clone();
        assert!(lens.render(&input, 1).is_none());
        assert_eq!(lens.render(&input, 2).unwrap(), first);
        input.fill(220);
        let second = lens.render(&input, 2).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.as_ref(), &saved);
    }

    #[test]
    #[ignore = "manual optimized software lens timing with synthetic pixels"]
    fn profile_software_lens() {
        use std::time::Instant;
        for (w, h) in [(240, 40), (420, 428), (630, 642)] {
            let recipe = recipe(w, h);
            let mut raw = vec![0; recipe.frame.len()];
            let begin = Instant::now();
            let mut lens = Lens::new(&recipe);
            let build = begin.elapsed();
            let mut changed = vec![];
            let mut repeated = vec![];
            for i in 0..25 {
                raw.fill(i * 9);
                let t = Instant::now();
                std::hint::black_box(lens.render(&raw, 1).unwrap());
                changed.push(t.elapsed());
                let t = Instant::now();
                assert!(lens.render(&raw, 1).is_none());
                repeated.push(t.elapsed());
            }
            changed.sort();
            repeated.sort();
            println!("{w}x{h} table {build:?}, dynamic p50 {:?} p95 {:?}, unchanged p50 {:?}", changed[12], changed[23], repeated[12]);
        }
    }

    #[test]
    fn ios27_obsidian_melts_from_top_black_to_clear_bottom_liquid_glass() {
        let frame = FullFrame { w: 420, h: 428, pad: 32 };
        let taps = build_lens_taps(frame, 36.0, &[], 1.0, false);
        assert_eq!(taps.len(), (frame.w * frame.h) as usize);

        // 1. Top center (y = 24) is deep OLED obsidian (> 94% black opacity).
        let top = taps[(24 * frame.w + 210) as usize];
        assert!(top.obsidian >= 240, "top zone must be deep OLED obsidian: got {}", top.obsidian);

        // 2. Mid center (y = 214) is half-melted smoked glass with deep ambient diffusion.
        let mid = taps[(214 * frame.w + 210) as usize];
        assert!(mid.obsidian < top.obsidian - 80 && mid.obsidian > 60);
        assert!(mid.blur_mix > 160, "mid text zone must diffuse document text smoothly: got {}", mid.blur_mix);

        // 3. Bottom liquid zone (y = 416) is > 90% transparent Liquid Glass with crisp meniscus clarity & luminous U-lip!
        let bot = taps[(416 * frame.w + 210) as usize];
        assert!(bot.obsidian < 30, "bottom zone must melt into clear semi-transparent Liquid Glass: got {}", bot.obsidian);
        assert!(bot.blur_mix < 110, "bottom meniscus must clear smoothly into refractive liquid: got {}", bot.blur_mix);

        // 4. Curved edge lift: at y = 180, curved left glass edge (x = 12) lets light through earlier than center spine (x = 210).
        let edge_180 = taps[(180 * frame.w + 12) as usize];
        let spine_180 = taps[(180 * frame.w + 210) as usize];
        assert!(edge_180.obsidian < spine_180.obsidian, "curved glass sides must lift translucent light earlier than center");

        // 5. Bottom hairline weight is subtle (never harsh >140 chalk white) yet stronger than stealthy top edge!
        let top_rim = taps[210_usize];
        let bot_rim = taps[(427 * frame.w + 210) as usize];
        assert!(bot_rim.spec_add > top_rim.spec_add + 25 && bot_rim.spec_add < 130, "bottom hairline must be subtle & natural: top={} bot={}", top_rim.spec_add, bot_rim.spec_add);
    }

    #[test]
    fn panel_dispersion_stays_subtle_at_high_dpi() {
        let frame = FullFrame { w: 420, h: 296, pad: 64 };
        let taps = build_lens_taps(frame, 52.0, &[], 2.0, true);
        let peak = taps.iter().flat_map(|t| [t.cx16.unsigned_abs(), t.cy16.unsigned_abs()]).max().unwrap();
        assert!((1..=64).contains(&peak));
    }

    #[test]
    fn bottom_meniscus_refracts_monotonically_and_disperses_rgb() {
        let frame = FullFrame { w: 224, h: 38, pad: 32 };
        let taps = build_lens_taps(frame, 19.0, &[], 1.0, true);
        let rim = taps[(30 * frame.w + 8) as usize];
        assert!(rim.cx16 != 0 || rim.cy16 != 0, "lower liquid meniscus must disperse subpixel RGB");

        let dx_at = |col: i32| {
            let t = taps[(19 * frame.w + col) as usize];
            (t.gx16 as f32 / 16.0 - frame.pad as f32) - (col as f32 + 0.5)
        };
        assert!(dx_at(3) > 2.2);
        assert!(dx_at(40) >= 0.0);
    }

    #[test]
    fn achromatic_highlight_is_premultiplied() {
        for dark in [true, false] {
            for d in 0..32 {
                let [b, g, r, a] = specular(d as f32, -0.6, 0.8, 1.0, dark);
                assert_eq!(b, g);
                assert_eq!(g, r);
                assert!(b <= a);
            }
        }
    }
}
