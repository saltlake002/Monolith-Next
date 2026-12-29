//! A piece of glass: backdrop, tint, rim, shadow and content that all follow one shape.
//!
//! The shape is five numbers in one property set. Springs run on those numbers inside the
//! compositor, and everything else is an expression of them, so no part can lag behind another.
use crate::effect::Effect;
use crate::gfx::Gfx;
use smooth_motion::{Animated, Spring};
use smooth_shapes::color::{rgb, Color, Palette};
use smooth_shapes::{rect, Rect};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Foundation::{IReference, PropertyValue, TimeSpan};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

pub fn ui_color(c: Color) -> windows::UI::Color {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    windows::UI::Color { A: q(c.a), R: q(c.r), G: q(c.g), B: q(c.b) }
}
pub fn single(v: f32) -> Result<IReference<f32>> {
    PropertyValue::CreateSingle(v)?.cast()
}
pub fn span(d: Duration) -> TimeSpan {
    TimeSpan { Duration: (d.as_nanos() / 100) as i64 }
}

/// How the glass is made; shared by all pieces on one screen.
#[derive(Clone)]
pub enum Backdrop {
    /// What is behind the window, blurred live by the compositor.
    Live,
    /// The wallpaper, blurred once. Placed at the origin of the overlay.
    Wallpaper(CompositionBrush),
    Solid,
}

pub struct GlassStyle {
    pub backdrop: Backdrop,
    pub shadow: CompositionNineGridBrush,
    pub shadow_reach: f32,
    scale: f32,
}

impl GlassStyle {
    pub fn new(gfx: &Rc<Gfx>, backdrop: Backdrop, scale: f32, strength: f32) -> Result<GlassStyle> {
        // Keep `2 * corner <= 38 * scale` so NineGrid insets never collide even on a 38 DIP capsule!
        let (reach, corner) = ((40.0 * scale).round(), (18.0 * scale).round());
        let inset = reach + corner;
        let n = (inset * 2.0) as u32 + 2;
        let px = shadow_pixels(n, reach, corner, scale, strength);
        let layer = gfx.layer()?;
        layer.paint(n as f32, n as f32, 1.0, |p| p.raw(n, n, &px))?;
        layer.stretch()?;
        let nine = gfx.compositor.CreateNineGridBrush()?;
        nine.SetInsets(inset)?;
        nine.SetSource(layer.brush())?;
        Ok(GlassStyle { backdrop, shadow: nine, shadow_reach: reach, scale })
    }
}

/// Smooth Gaussian complementary error function `0.5 * erfc(x / sqrt(2))` (normal CDF `Phi(-x)`).
#[inline]
fn gaussian_step(x: f32) -> f32 {
    let z = (x * std::f32::consts::FRAC_1_SQRT_2).abs();
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let poly = t * (0.2548296 + t * (-0.28449674 + t * (1.4214137 + t * (-1.453152 + t * 1.0614054))));
    let erfc_z = poly * (-z * z).exp();
    0.5 * if x >= 0.0 { erfc_z } else { 2.0 - erfc_z }
}

fn shadow_pixels(n: u32, reach: f32, corner: f32, scale: f32, strength: f32) -> Vec<u8> {
    let half = n as f32 / 2.0;
    let edge = half - reach;
    let sigma = (12.0 * scale).max(2.0);
    let ao_sigma = (2.0 * scale).max(1.0);
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (px, py) = ((x as f32 + 0.5 - half).abs(), (y as f32 + 0.5 - half).abs());
            let (qx, qy) = (px - edge + corner, py - edge + corner);
            let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner;
            // True Quartz-style 2D Gaussian convolution (`gaussian_step` has NO flat `d.max(0)` plateau!)
            // plus a whisper-light contact AO right at the boundary, tapering cleanly to 0 at `reach`.
            let window = 1.0 - ((d / reach).clamp(0.0, 1.0)).powi(4);
            let penumbra = gaussian_step(d / sigma) * 0.42;
            let contact = gaussian_step(d / ao_sigma) * 0.05;
            let a = ((penumbra + contact) * window * strength).clamp(0.0, 1.0);
            out.extend_from_slice(&[0, 0, 0, (a * 255.0).round() as u8]);
        }
    }
    out
}

/// Where a piece of glass is, in physical pixels of its overlay. `ax`/`ay` say which point of it
/// stays put while it grows: `(0.5, 1.0)` is the middle of the bottom edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f32,
}

pub struct Glass {
    gfx: Rc<Gfx>,
    pub root: ContainerVisual,
    props: CompositionPropertySet,
    backdrop: SpriteVisual,
    refract_layer: SpriteVisual,
    tint: SpriteVisual,
    reflection: SpriteVisual,
    lens: SpriteVisual,
    rays: RefCell<Option<(Shape, crate::optics::Refraction)>>,
    carried: RefCell<Option<SpriteVisual>>,
    retry_after: Cell<Option<Instant>>,
    sub_lenses: RefCell<Vec<Shape>>,
    material: Cell<Option<(f32, bool, crate::optics::Tone)>>,
    profile: Cell<Option<(f32, f32, f32, bool)>>,
    light: RefCell<Option<CompositionRadialGradientBrush>>,
    lit: Cell<u8>,
    nearby: Cell<Option<(f32, f32, u8)>>,
    pull: Cell<(i8, i8)>,
    shadow: SpriteVisual,
    rim: ShapeVisual,
    /// Clipped to the shape; its origin is the overlay's origin.
    pub content: ContainerVisual,
    /// Not clipped; its origin is the overlay's origin too.
    pub above: ContainerVisual,
    anchor: Cell<(f32, f32)>,
    values: RefCell<[Animated; 5]>,
    visible: Cell<bool>,
    pressed: Cell<bool>,
    /// Exact `(scale, offset_y)` snapped by a synchronous `press(true, None)` so an immediate
    /// `press(false, Some(_))` in the same frame seeds the release spring cleanly.
    press_from: Cell<Option<(f32, f32)>>,
    fade_until: Cell<Option<Instant>>,
    /// The current target is a smaller outline than the previous one (the island closing into
    /// its pill), so its optical bitmap would not fit the still larger live glass.
    shrinking: Cell<bool>,
    /// Blurs what other glass of the same window shows underneath.
    frost: RefCell<Option<SpriteVisual>>,
}

const NAMES: [&HSTRING; 5] = [h!("px"), h!("py"), h!("w"), h!("h"), h!("r")];
const PRESS_SCALE: f32 = 0.96;
const PRESS_DROP: f32 = 1.0;

// Distances are in DIPs. Keep the actual input region and content at their
// original size. Inside the island the high-rate pointer path owns the sheen.
fn proximity((x, y, w, h): (f32, f32, f32, f32)) -> Option<(f32, f32, u8)> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let (px, py) = (x.clamp(0., w), y.clamp(0., h));
    let d2 = (x - px).powi(2) + (y - py).powi(2);
    if d2 <= 0. || d2 >= 24. * 24. {
        return None;
    }
    let a = 1. - d2.sqrt() / 24.;
    let strength = (8. * a * a * (3. - 2. * a)).round() as u8;
    (strength != 0).then_some((px / w, py / h, strength))
}

fn can_reverse_pop_in(fade_until: Option<Instant>, now: Instant) -> bool {
    fade_until.is_some_and(|t| now < t)
}

fn press_release_from(from: Option<(f32, f32)>, on: Option<Spring>) -> (Option<f32>, Option<f32>) {
    match from {
        Some((s, y)) if on.is_some() => (Some(s), Some(y)),
        _ => (None, None),
    }
}

impl Glass {
    pub fn new(gfx: &Rc<Gfx>, overlay: (f32, f32)) -> Result<Glass> {
        let c = &gfx.compositor;
        let props = c.CreatePropertySet()?;
        for n in NAMES.iter().chain(&[h!("ax"), h!("ay"), h!("ex"), h!("ey")]) {
            props.InsertScalar(n, 0.0)?;
        }
        let expr = |e: &HSTRING| -> Result<ExpressionAnimation> {
            let x = c.CreateExpressionAnimationWithExpression(e)?;
            x.SetReferenceParameter(h!("g"), &props)?;
            Ok(x)
        };
        const POS: &str = "Vector2(g.px - g.w * g.ax - g.ex, g.py - g.h * g.ay - g.ey)";
        let pos2 = expr(&HSTRING::from(POS))?;
        let pos3 = expr(&HSTRING::from("Vector3(g.px - g.w * g.ax - g.ex, g.py - g.h * g.ay - g.ey, 0)"))?;
        let size = expr(h!("Vector2(g.w + 2 * g.ex, g.h + 2 * g.ey)"))?;
        let radius = expr(h!("Vector2(Min(g.r, g.h / 2), Min(g.r, g.h / 2))"))?;

        let geo = c.CreateRoundedRectangleGeometry()?;
        geo.StartAnimation(h!("Offset"), &pos2)?;
        geo.StartAnimation(h!("Size"), &size)?;
        geo.StartAnimation(h!("CornerRadius"), &radius)?;

        let root = c.CreateContainerVisual()?;
        let shadow = c.CreateSpriteVisual()?;
        let body = c.CreateContainerVisual()?;
        body.SetSize(Vector2 { X: overlay.0, Y: overlay.1 })?;
        body.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;
        let (backdrop, refract_layer, tint) = (c.CreateSpriteVisual()?, c.CreateSpriteVisual()?, c.CreateSpriteVisual()?);
        let reflection = c.CreateSpriteVisual()?;
        let lens = c.CreateSpriteVisual()?;
        // Physical optical order: backdrop -> refracted outer meniscus -> crystal volume tint -> bevel caustics -> surface reflection.
        for v in [&backdrop, &refract_layer, &tint, &lens, &reflection] {
            v.StartAnimation(h!("Offset"), &pos3)?;
            v.StartAnimation(h!("Size"), &size)?;
            body.Children()?.InsertAtTop(v)?;
        }
        let content = c.CreateContainerVisual()?;
        body.Children()?.InsertAtTop(&content)?;
        let above = c.CreateContainerVisual()?;

        let rim = c.CreateShapeVisual()?;
        rim.SetSize(Vector2 { X: overlay.0, Y: overlay.1 })?;
        let line = c.CreateRoundedRectangleGeometry()?;
        line.StartAnimation(h!("Offset"), &expr(h!("Vector2(g.px - g.w * g.ax - g.ex + 0.5, g.py - g.h * g.ay - g.ey + 0.5)"))?)?;
        line.StartAnimation(h!("Size"), &expr(h!("Vector2(Max(g.w + 2 * g.ex - 1, 0), Max(g.h + 2 * g.ey - 1, 0))"))?)?;
        line.StartAnimation(h!("CornerRadius"), &expr(h!("Vector2(Max(Min(g.r, g.h / 2) - 0.5, 0), Max(Min(g.r, g.h / 2) - 0.5, 0))"))?)?;
        let shape = c.CreateSpriteShapeWithGeometry(&line)?;
        shape.SetStrokeThickness(1.0)?;
        rim.Shapes()?.Append(&shape)?;
        // Contiguous inner meniscus cushion (1.0..2.4px, zero gap so it never reads as a double border).
        let bevel = c.CreateRoundedRectangleGeometry()?;
        bevel.StartAnimation(h!("Offset"), &expr(h!("Vector2(g.px - g.w * g.ax - g.ex + 1.4, g.py - g.h * g.ay - g.ey + 1.4)"))?)?;
        bevel.StartAnimation(h!("Size"), &expr(h!("Vector2(Max(g.w + 2 * g.ex - 2.8, 0), Max(g.h + 2 * g.ey - 2.8, 0))"))?)?;
        bevel.StartAnimation(h!("CornerRadius"), &expr(h!("Vector2(Max(Min(g.r, g.h / 2) - 1.4, 0), Max(Min(g.r, g.h / 2) - 1.4, 0))"))?)?;
        let inner = c.CreateSpriteShapeWithGeometry(&bevel)?;
        inner.SetStrokeThickness(1.4)?;
        rim.Shapes()?.Append(&inner)?;

        let kids = root.Children()?;
        kids.InsertAtTop(&shadow)?;
        kids.InsertAtTop(&body)?;
        kids.InsertAtTop(&rim)?;
        kids.InsertAtTop(&above)?;
        root.SetIsVisible(false)?;
        Ok(Glass {
            gfx: gfx.clone(),
            root,
            props,
            backdrop,
            refract_layer,
            tint,
            reflection,
            lens,
            rays: RefCell::new(None),
            carried: RefCell::new(None),
            retry_after: Cell::new(None),
            sub_lenses: RefCell::new(Vec::new()),
            material: Cell::new(None),
            profile: Cell::new(None),
            light: RefCell::new(None),
            lit: Cell::new(0),
            nearby: Cell::new(None),
            pull: Cell::new((0, 0)),
            shadow,
            rim,
            content,
            above,
            anchor: Cell::new((0.0, 0.0)),
            values: RefCell::new([Animated::new(0.0); 5]),
            visible: Cell::new(false),
            pressed: Cell::new(false),
            press_from: Cell::new(None),
            fade_until: Cell::new(None),
            shrinking: Cell::new(false),
            frost: RefCell::new(None),
        })
    }

    /// For glass that lies on other glass. The live backdrop only knows what is behind the window, so
    /// without this the text underneath would shine through. Call it before `style`.
    pub fn over(&self) -> Result<()> {
        let v = self.gfx.compositor.CreateSpriteVisual()?;
        v.StartAnimation(h!("Offset"), &self.expr(h!("Vector3(g.px - g.w * g.ax, g.py - g.h * g.ay, 0)"))?)?;
        v.StartAnimation(h!("Size"), &self.expr(h!("Vector2(g.w, g.h)"))?)?;
        self.backdrop.Parent()?.Children()?.InsertAbove(&v, &self.backdrop)?;
        self.frost.replace(Some(v));
        Ok(())
    }
    /// A formula in which `g` is the shape.
    fn expr(&self, e: &HSTRING) -> Result<ExpressionAnimation> {
        let x = self.gfx.compositor.CreateExpressionAnimationWithExpression(e)?;
        x.SetReferenceParameter(h!("g"), &self.props)?;
        Ok(x)
    }

    pub fn style(&self, s: &GlassStyle, p: &Palette, crystal: bool) -> Result<()> {
        let c = &self.gfx.compositor;
        let clear = crystal && !matches!(s.backdrop, Backdrop::Solid);
        let density = p.tint.0.a.clamp(0.30, 0.95);
        let tone = crate::optics::Tone::new(true, density);
        let apply_backdrop = |source: &CompositionBrush| -> Result<CompositionBrush> {
            let src = CompositionEffectSourceParameter::Create(h!("behind"))?;
            let sat = Effect::saturation(src.cast::<IGraphicsEffectSource>()?, if clear { tone.sat } else { 1.55 });
            if clear {
                let toned = Effect::color_matrix(sat.cast::<IGraphicsEffectSource>()?, tone.scale, tone.bias);
                if let Ok(factory) = c.CreateEffectFactory(&toned) {
                    let brush = factory.CreateBrush()?;
                    brush.SetSourceParameter(h!("behind"), source)?;
                    return brush.cast();
                }
            }
            let brush = c.CreateEffectFactory(&sat)?.CreateBrush()?;
            brush.SetSourceParameter(h!("behind"), source)?;
            brush.cast()
        };
        match &s.backdrop {
            Backdrop::Live => {
                if let Ok(behind) = c.CreateHostBackdropBrush() {
                    let behind: CompositionBrush = behind.cast()?;
                    self.backdrop.SetBrush(&apply_backdrop(&behind)?)?;
                } else {
                    self.backdrop.SetBrush(&c.CreateColorBrushWithColor(ui_color(p.solid))?)?;
                }
            }
            Backdrop::Wallpaper(b) => {
                if clear {
                    self.backdrop.SetBrush(&apply_backdrop(b)?)?;
                } else {
                    self.backdrop.SetBrush(b)?;
                }
            }
            Backdrop::Solid => self.backdrop.SetBrush(&c.CreateColorBrushWithColor(ui_color(p.solid))?)?,
        }
        if let Some(f) = &*self.frost.borrow() {
            let live = matches!(s.backdrop, Backdrop::Live);
            if live {
                let src = CompositionEffectSourceParameter::Create(h!("below"))?;
                let brush = c.CreateEffectFactory(&Effect::blur(src.cast::<IGraphicsEffectSource>()?, s.shadow_reach * 0.6))?.CreateBrush()?;
                brush.SetSourceParameter(h!("below"), &c.CreateBackdropBrush()?)?;
                f.SetBrush(&brush)?;
            }
            f.SetIsVisible(live)?;
        }
        // The wallpaper is drawn as if the sprite were the whole screen.
        let expr = |e: &HSTRING| self.expr(e);
        if let Backdrop::Wallpaper(_) = s.backdrop {
            self.backdrop.StopAnimation(h!("Offset"))?;
            self.backdrop.StopAnimation(h!("Size"))?;
            self.backdrop.SetOffset(Vector3::default())?;
            self.backdrop.SetSize(self.rim.Size()?)?;
        } else {
            self.backdrop.StartAnimation(h!("Offset"), &expr(h!("Vector3(g.px - g.w * g.ax, g.py - g.h * g.ay, 0)"))?)?;
            self.backdrop.StartAnimation(h!("Size"), &expr(h!("Vector2(g.w, g.h)"))?)?;
        }
        let gradient = |dx: f32, stops: &[(f32, Color)]| -> Result<CompositionLinearGradientBrush> {
            let b = c.CreateLinearGradientBrush()?;
            b.SetStartPoint(Vector2 { X: 0., Y: 0. })?;
            b.SetEndPoint(Vector2 { X: dx, Y: 1. })?;
            for &(at, color) in stops {
                b.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, ui_color(color))?)?;
            }
            Ok(b)
        };
        let outline = self.rim.Shapes()?.GetAt(0)?.cast::<CompositionSpriteShape>()?;
        let bevel = self.rim.Shapes()?.GetAt(1)?.cast::<CompositionSpriteShape>()?;
        self.profile.set(None);
        self.clear_refraction();
        self.retry_after.set(None);
        self.material.set(clear.then_some((s.scale, matches!(s.backdrop, Backdrop::Live), tone)));
        self.refract_layer.SetIsVisible(clear)?;
        self.lens.SetIsVisible(clear)?;
        self.lens.Children()?.RemoveAll()?;
        // Never drop backdrop opacity below 1.0: raw unblurred background text must never bleed through.
        self.backdrop.SetOpacity(1.)?;
        self.tint.SetOpacity(1.)?;
        self.reflection.SetIsVisible(clear)?;
        self.lit.set(0);
        self.nearby.set(None);
        fade(&self.reflection, None, 0., Duration::ZERO, Duration::ZERO)?;
        self.light.replace(None);
        if clear {
            let white = Color::WHITE;
            let black = rgb(0x030305);
            self.rebuild_lens(self.target())?;
            // Transitional & wallpaper-fallback brushes match the iOS 27 Top-Obsidian -> Bottom-Liquid-Glass curve 1:1.
            self.tint.SetBrush(&gradient(0.0, &[(0.0, black.alpha(0.98)), (0.16, black.alpha(0.94)), (0.46, black.alpha(0.56)), (0.76, black.alpha(0.18)), (1.0, black.alpha(0.06))])?)?;
            outline.SetStrokeBrush(&gradient(0.15, &[(0.0, white.alpha(0.05)), (0.35, white.alpha(0.09)), (0.75, white.alpha(0.15)), (1.0, white.alpha(0.20))])?)?;
            bevel.SetStrokeBrush(&c.CreateColorBrushWithColor(ui_color(white.alpha(0.0)))?)?;
            // Interactive pointer sheen: subtle achromatic crystal reflection on hover.
            if let Ok(light) = c.CreateRadialGradientBrush() {
                light.SetEllipseRadius(Vector2 { X: 0.72, Y: 0.82 })?;
                let peak = 0.065;
                for (at, color) in [(0.0, white.alpha(peak)), (0.50, white.alpha(peak * 0.32)), (1.0, white.alpha(0.0))] {
                    light.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, ui_color(color))?)?;
                }
                self.reflection.SetBrush(&light)?;
                self.light.replace(Some(light));
            }
        } else {
            self.rim.SetIsVisible(true)?;
            self.tint.SetIsVisible(true)?;
            self.tint.SetBrush(&gradient(0., &[(0., p.tint.0), (1., p.tint.1)])?)?;
            outline.SetStrokeBrush(&gradient(0., &[(0., p.rim), (1., p.rim.alpha(p.rim.a * 0.3))])?)?;
            bevel.SetStrokeBrush(&c.CreateColorBrushWithColor(ui_color(Color::WHITE.alpha(0.)))?)?;
        }

        self.shadow.SetBrush(&s.shadow)?;
        let r = s.shadow_reach;
        // Subtle Apple Quartz vertical elevation offset (~3.8 DIP in clear mode, never a detached 12 DIP ghost silhouette!).
        let drop_y = (r * if clear { 0.09 } else { 0.14 }).round();
        self.shadow.StartAnimation(h!("Offset"), &expr(&HSTRING::from(format!("Vector3(g.px - g.w * g.ax - {r}, g.py - g.h * g.ay - {r} + {drop_y}, 0)")))?)?;
        self.shadow.StartAnimation(h!("Size"), &expr(&HSTRING::from(format!("Vector2(g.w + {}, g.h + {})", r * 2.0, r * 2.0)))?)
    }

    pub fn reflect(&self, point: Option<(f32, f32)>, compact: bool, spring: Option<Spring>) -> Result<()> {
        self.nearby.set(None);
        self.illuminate(point, compact, spring, if point.is_some() { 8 } else { 0 })
    }

    pub fn approach(&self, local: Option<(f32, f32, f32, f32)>, spring: Option<Spring>) -> Result<()> {
        let near = local.filter(|_| spring.is_some() && !self.pressed.get()).and_then(proximity);
        if self.nearby.replace(near) == near {
            return Ok(());
        }
        self.illuminate(near.map(|(x, y, _)| (x, y)), true, spring, near.map_or(0, |p| p.2))
    }

    fn illuminate(&self, point: Option<(f32, f32)>, compact: bool, spring: Option<Spring>, lit: u8) -> Result<()> {
        let gain = lit as f32 / 8.;
        if let Some(brush) = self.light.borrow().as_ref() {
            if self.lit.replace(lit) != lit {
                let ms = if lit > 0 { 85 } else { 155 };
                fade(&self.reflection, None, gain, if spring.is_some() { Duration::from_millis(ms) } else { Duration::ZERO }, Duration::ZERO)?;
            }
            if let Some((x, y)) = point {
                // The reflection travels up the curved sides as it approaches a bevel.
                let edge = (2. * x - 1.).powi(2);
                brush.SetEllipseCenter(Vector2 { X: 0.04 + 0.92 * x, Y: (0.09 + 0.82 * y - 0.16 * edge).max(0.) })?;
            }
        }
        let pull = point.filter(|_| compact && spring.is_some() && !self.pressed.get()).map_or((0, 0), |(x, y)| (((x - 0.5) * 8. * gain).round() as i8, ((y - 0.5) * 4. * gain).round() as i8));
        self.magnet(pull, spring)
    }

    // Quantize only the spring targets. The compositor interpolates the motion
    // without a per-frame layout, hit-region change or refraction rebuild.
    fn magnet(&self, pull: (i8, i8), spring: Option<Spring>) -> Result<()> {
        let was = self.pull.replace(pull);
        let k = self.material.get().map_or(1., |m| m.0);
        // Stretch the clip, rim and refracted bitmap together, leaving text sharp.
        // No lens map, texture or layout is invalidated by the displacement.
        if pull.0.abs() != was.0.abs() {
            go(&self.props, h!("ex"), None, pull.0.abs() as f32 * 0.22 * k, spring, Duration::ZERO)?;
        }
        if pull.1.abs() != was.1.abs() {
            go(&self.props, h!("ey"), None, pull.1.abs() as f32 * 0.24 * k, spring, Duration::ZERO)?;
        }
        if pull.0 != was.0 {
            go(&self.root, h!("Offset.X"), None, pull.0 as f32 * 0.40 * k, spring, Duration::ZERO)?;
        }
        if pull.1 != was.1 {
            go(&self.root, h!("Offset.Y"), None, pull.1 as f32 * 0.36 * k, spring, Duration::ZERO)?;
        }
        Ok(())
    }

    pub fn resize_overlay(&self, w: f32, h: f32) -> Result<()> {
        let s = Vector2 { X: w, Y: h };
        self.rim.SetSize(s)?;
        self.content.Parent()?.cast::<Visual>()?.SetSize(s)
    }

    /// Tie content of size `w`×`h` to the resting point: while the glass grows from its bottom
    /// edge the content stays on that edge and is only uncovered.
    pub fn pin(&self, v: &ContainerVisual, w: f32, h: f32) -> Result<()> {
        v.SetSize(Vector2 { X: w, Y: h })?;
        let x = self.gfx.compositor.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector3(g.px - {w} * g.ax, g.py - {h} * g.ay, 0)")))?;
        x.SetReferenceParameter(h!("g"), &self.props)?;
        v.StartAnimation(h!("Offset"), &x)
    }

    fn numbers(&self, s: Shape) -> [f32; 5] {
        let (ax, ay) = self.anchor.get();
        [s.rect.x + s.rect.w * ax, s.rect.y + s.rect.h * ay, s.rect.w, s.rect.h, s.radius]
    }

    /// Change the resting point without moving anything.
    pub fn set_anchor(&self, ax: f32, ay: f32) -> Result<()> {
        if self.anchor.get() == (ax, ay) {
            return Ok(());
        }
        let now = Instant::now();
        let shape = self.shape(now);
        self.anchor.set((ax, ay));
        self.props.InsertScalar(h!("ax"), ax)?;
        self.props.InsertScalar(h!("ay"), ay)?;
        self.move_to(shape, None)
    }

    fn rebuild_lens(&self, s: Shape) -> Result<()> {
        let Some((scale, _, tone)) = self.material.get() else { return Ok(()) };
        let (w, h, r) = (s.rect.w, s.rect.h, s.radius);
        // Compact capsules float closer to the desktop (~62% airy shadow opacity) than large expanded sheets.
        let _ = self.shadow.SetOpacity(if h <= 64.0 * scale { 0.62 } else { 1.0 });
        let min_half = (w.min(h) * 0.5 - 1.0).max(2.0);
        if w < 2. || h < 2. {
            self.clear_refraction();
            return Ok(());
        }
        if self.profile.get() == Some((w, h, r, tone.dark)) {
            return Ok(());
        }
        self.profile.set(Some((w, h, r, tone.dark)));
        if w * h > 2_200_000.0 {
            self.clear_refraction();
        } else {
            self.carry_refraction();
        }
        crate::optics::prepare(&self.gfx, &self.lens, r, min_half, scale, tone.dark)
    }

    pub fn set_sub_lenses(&self, subs: Vec<Shape>) {
        if *self.sub_lenses.borrow() != subs {
            self.sub_lenses.replace(subs);
            self.carry_refraction();
        }
    }

    pub fn quiet_refraction(&self) -> bool {
        self.rays.borrow().as_ref().is_some_and(|(_, sample)| sample.quiet())
    }

    pub fn has_refraction(&self) -> bool {
        self.rays.borrow().is_some() || self.carried.borrow().is_some()
    }

    /// Keep the displayed pixels for a fade, but revoke in-flight work.
    /// Clear this lens before the next reveal to get a fresh ticket.
    pub fn freeze_refraction(&self) {
        if let Some((_, lens)) = self.rays.borrow().as_ref() {
            lens.freeze();
        }
    }

    fn release_carry(&self) {
        if let Some(v) = self.carried.take() {
            let _ = self.refract_layer.Children().and_then(|c| c.Remove(&v));
        }
    }

    // Preserve only the last composited picture. The capture ticket, tables
    // and CPU buffers can retire immediately, including mid-reversal.
    fn carry_refraction(&self) {
        let Some((_, sample)) = self.rays.take() else { return };
        if let Some(v) = sample.visual() {
            self.release_carry();
            self.carried.replace(Some(v.clone()));
        } else {
            sample.detach(&self.refract_layer);
        }
    }

    pub(crate) fn follow_outline(&self, v: &SpriteVisual, shape: Shape) -> Result<()> {
        // Re-evaluate on the compositor clock, including between UI samples.
        // A changing edge radius adds a slight optical squeeze. Fade extreme
        // aspect ratios into the native live backdrop instead of stretching text.
        let (w, h, r) = (shape.rect.w, shape.rect.h, shape.radius);
        let scale = self.expr(&HSTRING::from(format!("Vector3(g.w / {w}, g.h / {h}, 1) * (1 + Clamp((g.r - {r}) / {h}, 0, 0.25) * 0.08)")))?;
        let opacity = self.expr(&HSTRING::from(format!("Clamp(1.15 - Max(Abs(g.w / {w} - 1), Abs(g.h / {h} - 1)) * 1.1, 0, 1)")))?;
        v.StartAnimation(h!("Scale"), &scale)?;
        v.StartAnimation(h!("Opacity"), &opacity)
    }

    pub fn clear_refraction(&self) {
        self.release_carry();
        if let Some((_, rays)) = self.rays.take() {
            rays.detach(&self.refract_layer);
        }
        if self.material.get().is_some() {
            let _ = self.lens.SetIsVisible(true);
            let _ = self.tint.SetIsVisible(true);
            let _ = self.rim.SetIsVisible(true);
        }
    }

    pub fn refract(&self, now: Instant, output: crate::optics::OutputBounds, request: bool) -> Result<()> {
        if self.retry_after.get().is_some_and(|deadline| deadline > now) {
            return Ok(());
        }
        self.refresh_lens(now, output, request).inspect_err(|_| {
            self.clear_refraction();
            self.retry_after.set(Some(now + Duration::from_secs(1)));
        })
    }

    fn refresh_lens(&self, now: Instant, output: crate::optics::OutputBounds, request: bool) -> Result<()> {
        let Some((k, true, tone)) = self.material.get() else { return Ok(()) };
        if !self.visible() {
            return Ok(());
        }
        let shape = self.target();
        // The outgoing lens follows the reversible spring while a large
        // sheet folds. Do not sample a cropped pill until it fits.
        if self.shrinking.get() && is_shrinking(self.shape(now), shape) {
            return Ok(());
        }
        let r = shape.rect;
        if r.w < 4.0 || r.h < 4.0 || r.w * r.h > 2_200_000.0 {
            // Never leave lens/tint/rim hidden when a HiDPI sheet exceeds the refraction pixel cap.
            self.clear_refraction();
            return Ok(());
        }
        // The worker tracks translation via view revisions. Local lens taps and
        // blur textures are independent of the screen origin.
        if self.rays.borrow().as_ref().is_some_and(|(target, rays)| target.rect.w != r.w || target.rect.h != r.h || target.radius != shape.radius || rays.generation != self.gfx.generation()) {
            self.clear_refraction();
        }
        let mut slot = self.rays.borrow_mut();
        if slot.is_none() && request {
            let subs = self.sub_lenses.borrow();
            *slot = Some((shape, crate::optics::Refraction::new(&self.gfx, &self.refract_layer, shape, &subs, k, tone)?));
        }
        if let Some((target, sample)) = slot.as_mut() {
            *target = shape;
            if sample.update(output, output.left + r.x.round() as i32, output.top + r.y.round() as i32, request)? {
                if let Some(v) = sample.visual() {
                    self.follow_outline(v, shape)?;
                }
                self.release_carry();
                // Keep the system backdrop, tint and rim until a real frame is painted.
                self.lens.SetIsVisible(false)?;
                self.tint.SetIsVisible(false)?;
                self.rim.SetIsVisible(false)?;
            }
        }
        Ok(())
    }

    /// Head for a shape. `None` jumps there.
    pub fn move_to(&self, s: Shape, spring: Option<Spring>) -> Result<()> {
        let now = Instant::now();
        let was = self.target();
        if (s.rect.w, s.rect.h) != (was.rect.w, was.rect.h) {
            self.magnet((0, 0), spring)?;
            if let Some(light) = self.light.borrow().as_ref() {
                let k = self.material.get().map_or(1., |m| m.0);
                light.SetEllipseRadius(Vector2 { X: (128. * k / s.rect.w.max(1.)).clamp(0.24, 0.78), Y: (108. * k / s.rect.h.max(1.)).clamp(0.22, 0.94) })?;
            }
            let next_area = s.rect.w * s.rect.h;
            let prev_area = was.rect.w * was.rect.h;
            self.shrinking.set(next_area < prev_area);
            if prev_area > 0.0 && (next_area > prev_area * 3.0 || prev_area > next_area * 3.0 || next_area > 2_200_000.0) {
                // On extreme size jumps `follow_outline` fades the carried bitmap to 0;
                // restore native tint/rim/lens immediately so raw unblurred backdrop never flashes.
                self.clear_refraction();
            }
        }
        self.rebuild_lens(s)?;
        let target = self.numbers(s);
        let mut vals = self.values.borrow_mut();
        for (i, a) in vals.iter_mut().enumerate() {
            if a.target() == target[i] && (spring.is_some() || a.settled(now)) {
                continue;
            }
            drive(&self.gfx.compositor, &self.props, NAMES[i], a, target[i], spring, now)?;
        }
        Ok(())
    }
    /// Where it is on screen right now.
    pub fn shape(&self, now: Instant) -> Shape {
        let v = self.values.borrow();
        let [px, py, w, h, r] = [0, 1, 2, 3, 4].map(|i| v[i].value(now));
        let (ax, ay) = self.anchor.get();
        Shape { rect: rect(px - w * ax, py - h * ay, w, h), radius: r }
    }
    pub fn target(&self) -> Shape {
        let v = self.values.borrow();
        let [px, py, w, h, r] = [0, 1, 2, 3, 4].map(|i| v[i].target());
        let (ax, ay) = self.anchor.get();
        Shape { rect: rect(px - w * ax, py - h * ay, w, h), radius: r }
    }
    pub fn settled(&self, now: Instant) -> bool {
        self.values.borrow().iter().all(|v| v.settled(now))
    }
    pub fn visible(&self) -> bool {
        self.visible.get()
    }
    pub fn show(&self) -> Result<()> {
        if self.leaving() {
            self.clear_refraction();
        }
        let was_pressed = self.pressed.replace(false);
        self.press_from.set(None);
        self.visible.set(true);
        self.fade_until.set(None);
        self.root.SetIsVisible(true)?;
        if was_pressed {
            go(&self.root, h!("Offset.Y"), None, 0.0, None, Duration::ZERO)?;
        }
        fade(&self.root, None, 1.0, Duration::ZERO, Duration::ZERO)?;
        scale(&self.root, None, 1.0, None, Duration::ZERO)
    }
    pub fn hide(&self) -> Result<()> {
        let was_pressed = self.pressed.replace(false);
        self.press_from.set(None);
        self.reflect(None, false, None)?;
        if was_pressed {
            go(&self.root, h!("Offset.Y"), None, 0.0, None, Duration::ZERO)?;
        }
        self.clear_refraction();
        self.visible.set(false);
        self.fade_until.set(None);
        self.root.SetIsVisible(false)
    }
    /// Give way a little under the finger.
    pub fn press(&self, down: bool, on: Option<Spring>) -> Result<()> {
        if self.pressed.replace(down) == down {
            if down {
                self.magnet((0, 0), on)?;
            }
            return Ok(());
        }
        let k = self.material.get().map_or(1., |m| m.0);
        let r = self.target().rect;
        self.root.SetCenterPoint(Vector3 { X: r.cx(), Y: r.cy(), Z: 0.0 })?;
        if down {
            self.nearby.set(None);
            self.magnet((0, 0), on)?;
            let drop = PRESS_DROP * k;
            self.press_from.set(on.is_none().then_some((PRESS_SCALE, drop)));
            go(&self.root, h!("Offset.Y"), None, drop, on, Duration::ZERO)?;
            scale(&self.root, None, PRESS_SCALE, on, Duration::ZERO)
        } else {
            let (scale_from, y_from) = press_release_from(self.press_from.take(), on);
            let target_y = self.pull.get().1 as f32 * 0.36 * k;
            go(&self.root, h!("Offset.Y"), y_from, target_y, on, Duration::ZERO)?;
            scale(&self.root, scale_from, 1.0, on, Duration::ZERO)
        }
    }
    /// The point that stays while the glass grows, for expressions about it.
    pub(crate) fn rest(&self, v: &Visual) -> Result<()> {
        let x = self.gfx.compositor.CreateExpressionAnimationWithExpression(h!("Vector3(g.px, g.py, 0)"))?;
        x.SetReferenceParameter(h!("g"), &self.props)?;
        v.StartAnimation(h!("CenterPoint"), &x)
    }
    pub fn anchor(&self) -> (f32, f32) {
        self.anchor.get()
    }
    /// Fade and scale in from the point nearest its owner, or reverse an in-flight `pop_out`.
    pub fn pop_in(&self, from: (f32, f32), time: Duration) -> Result<()> {
        if time.is_zero() {
            return self.show();
        }
        if can_reverse_pop_in(self.fade_until.get(), Instant::now()) {
            self.clear_refraction();
            let was_pressed = self.pressed.replace(false);
            self.press_from.set(None);
            self.visible.set(true);
            self.fade_until.set(None);
            self.root.SetIsVisible(true)?;
            if was_pressed {
                go(&self.root, h!("Offset.Y"), None, 0.0, None, Duration::ZERO)?;
            }
            fade(&self.root, None, 1.0, time, Duration::ZERO)?;
            return zoom(&self.root, None, 1.0, time);
        }
        self.show()?;
        self.root.SetCenterPoint(Vector3 { X: from.0, Y: from.1, Z: 0.0 })?;
        fade(&self.root, Some(0.0), 1.0, time, Duration::ZERO)?;
        zoom(&self.root, Some(0.93), 1.0, time)
    }
    pub fn pop_out(&self, time: Duration) -> Result<()> {
        if time.is_zero() || !self.visible() {
            return self.hide();
        }
        if self.pressed.replace(false) {
            self.press_from.set(None);
            go(&self.root, h!("Offset.Y"), None, 0.0, None, Duration::ZERO)?;
        }
        self.visible.set(false);
        // The composition layer can fade on its own. Revoke the capture immediately.
        self.freeze_refraction();
        self.fade_until.set(Some(Instant::now() + time));
        fade(&self.root, None, 0.0, time, Duration::ZERO)?;
        zoom(&self.root, None, 0.96, time)
    }
    /// On its way out, but still to be seen.
    pub fn leaving(&self) -> bool {
        self.fade_until.get().is_some()
    }
    /// Finish a `pop_out`. Returns when to call again.
    pub fn tick(&self, now: Instant) -> Result<Option<Instant>> {
        match self.fade_until.get() {
            Some(t) if now >= t => self.hide().map(|_| None),
            other => Ok(other),
        }
    }
}

/// The optical bitmap is rendered for the target outline, so while a sheet is closing into its
/// smaller target the bitmap would show only its top-left corner. Growth, where the target is
/// larger, can reveal the bitmap through the live clip.
fn is_shrinking(live: Shape, target: Shape) -> bool {
    live.rect.w * live.rect.h > target.rect.w * target.rect.h + 1.0
}

/// Run one number on a spring in the compositor, starting from where it is and how fast it moves.
pub fn drive(c: &Compositor, props: &CompositionPropertySet, name: &HSTRING, a: &mut Animated, target: f32, spring: Option<Spring>, now: Instant) -> Result<()> {
    let from = a.value(now);
    let v = a.go(now, target, spring);
    match spring {
        Some(s) if !a.settled(now) => {
            let x = c.CreateSpringScalarAnimation()?;
            x.SetDampingRatio(s.zeta)?;
            x.SetPeriod(span(s.period()))?;
            x.SetInitialValue(&single(from)?)?;
            x.SetInitialVelocity(v)?;
            x.SetFinalValue(&single(target)?)?;
            props.StartAnimation(name, &x)
        }
        _ => {
            props.InsertScalar(name, target)?;
            put(props, name, target)
        }
    }
}

pub fn fade(v: &impl Interface, from: Option<f32>, to: f32, time: Duration, delay: Duration) -> Result<()> {
    let v: Visual = v.cast()?;
    if time.is_zero() {
        v.SetOpacity(to)?;
        return put(&v, h!("Opacity"), to);
    }
    let c = v.Compositor()?;
    let a = c.CreateScalarKeyFrameAnimation()?;
    if let Some(f) = from {
        a.InsertKeyFrame(0.0, f)?;
    }
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease(&c)?)?;
    a.SetDuration(span(time))?;
    if !delay.is_zero() {
        a.SetDelayTime(span(delay))?;
        a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
    }
    v.StartAnimation(h!("Opacity"), &a)
}

/// Both sides of a visual's size, each animated on its own: other movements touch only one of them.
const SIDES: [&HSTRING; 2] = [h!("Scale.X"), h!("Scale.Y")];

pub fn zoom(v: &impl Interface, from: Option<f32>, to: f32, time: Duration) -> Result<()> {
    let v: Visual = v.cast()?;
    let c = v.Compositor()?;
    let a = c.CreateScalarKeyFrameAnimation()?;
    if let Some(f) = from {
        a.InsertKeyFrame(0.0, f)?;
    }
    a.InsertKeyFrameWithEasingFunction(1.0, to, &ease(&c)?)?;
    a.SetDuration(span(time.max(Duration::from_millis(1))))?;
    SIDES.iter().try_for_each(|n| v.StartAnimation(n, &a))
}

/// Set one number of something that may be moving, at once. An animation surely takes the place of
/// the one before. A value set after stopping that one can get lost, because the compositor skips
/// what it believes to be there already and does not know where the animation has got to.
pub fn put(o: &impl Interface, name: &HSTRING, v: f32) -> Result<()> {
    let o: CompositionObject = o.cast()?;
    let a = o.Compositor()?.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(0.0, v)?;
    a.InsertKeyFrame(1.0, v)?;
    a.SetDuration(span(Duration::from_millis(1)))?;
    o.StartAnimation(name, &a)
}

/// Send one number of something to a value: on a spring that starts from where it is, as fast as it
/// moves, or from `from`; without a spring at once. It sets out `after` a while.
pub fn go(o: &impl Interface, name: &HSTRING, from: Option<f32>, to: f32, on: Option<Spring>, after: Duration) -> Result<()> {
    let o: CompositionObject = o.cast()?;
    let c = o.Compositor()?;
    // A spring without a way to go would not even start, and leave everything as it is.
    let Some(s) = on.filter(|_| from != Some(to)) else {
        return put(&o, name, to);
    };
    let a = c.CreateSpringScalarAnimation()?;
    a.SetDampingRatio(s.zeta)?;
    a.SetPeriod(span(s.period()))?;
    a.SetFinalValue(&single(to)?)?;
    if let Some(f) = from {
        a.SetInitialValue(&single(f)?)?;
    }
    if !after.is_zero() {
        a.SetDelayTime(span(after))?;
        a.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
    }
    o.StartAnimation(name, &a)
}
pub fn scale(v: &impl Interface, from: Option<f32>, to: f32, on: Option<Spring>, after: Duration) -> Result<()> {
    SIDES.iter().try_for_each(|n| go(v, n, from, to, on, after))
}

/// Quick start, long soft landing.
pub fn ease(c: &Compositor) -> Result<CubicBezierEasingFunction> {
    c.CreateCubicBezierEasingFunction(Vector2 { X: 0.16, Y: 1.0 }, Vector2 { X: 0.3, Y: 1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(w: f32, h: f32) -> Shape {
        Shape { rect: rect(0.0, 0.0, w, h), radius: h.min(w) / 2.0 }
    }

    #[test]
    fn shrinking_sheet_waits_for_its_pill_outline_before_refracting() {
        assert!(is_shrinking(shape(420.0, 428.0), shape(178.0, 38.0)));
        assert!(is_shrinking(shape(179.0, 38.5), shape(178.0, 38.0)));
        assert!(!is_shrinking(shape(178.0, 38.0), shape(178.0, 38.0)));
        assert!(!is_shrinking(shape(178.0, 38.0), shape(420.0, 428.0)));
    }

    #[test]
    fn halo_is_bounded_monotone_and_yields_to_real_hover() {
        let p = |d| proximity((100. + d, 15., 100., 30.));
        assert_eq!(p(-1.), None);
        assert_eq!(p(0.), None);
        assert_eq!(p(1.), Some((1., 0.5, 8)));
        assert_eq!(p(12.), Some((1., 0.5, 4)));
        assert_eq!(p(24.), None);
        assert_eq!(proximity((-18., -18., 100., 30.)), None);
        let levels: Vec<_> = (1..=25).map(|i| p(i as f32).map_or(0, |p| p.2)).collect();
        assert!(levels.windows(2).all(|w| w[0] >= w[1]));
    }

    #[test]
    fn pop_in_reverses_only_while_fade_out_is_still_in_flight() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(40);
        assert!(can_reverse_pop_in(Some(t1 + Duration::from_millis(80)), t1));
        assert!(!can_reverse_pop_in(Some(t1), t1));
        assert!(!can_reverse_pop_in(Some(t0), t1));
        assert!(!can_reverse_pop_in(None, t1));
    }

    #[test]
    fn sync_press_seeds_immediate_release_spring_unless_reduced_motion() {
        let spring = Some(Spring::new(28.0, 0.64));
        assert_eq!(press_release_from(Some((PRESS_SCALE, 1.5)), spring), (Some(PRESS_SCALE), Some(1.5)));
        assert_eq!(press_release_from(Some((PRESS_SCALE, 1.5)), None), (None, None));
        assert_eq!(press_release_from(None, spring), (None, None));
    }
}
