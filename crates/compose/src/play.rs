//! What makes the island feel alive: coming out from under the pointer, drag previews,
//! screenshot flights and light spreading from a click. All of it runs in the compositor.
//! Sizes are physical pixels.
use crate::glass::{fade, go, scale, span, ui_color, Glass};
use crate::{Bitmap, Gfx, Painter};
use smooth_motion::Spring;
use smooth_shapes::color::Color;
use smooth_shapes::Rect;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

/// How far something is from its place, and how large.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Away {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

/// Takes a piece of glass over the edge of the screen and back. What the glass does by itself
/// happens inside, so neither has to know about the other.
pub struct Carrier {
    pub visual: ContainerVisual,
    /// From when on nothing of it can be seen.
    gone: Cell<Option<Instant>>,
}

/// Pure transition plan for `Carrier::enter`: only reset to `from` and honour `after` once
/// the carrier is completely out of sight; mid-exit reversals turn around from live state.
fn enter_plan(gone: Option<Instant>, now: Instant, from: Away, after: Duration) -> (Option<Away>, Duration) {
    if gone.is_some_and(|t| now >= t) {
        (Some(from), after)
    } else {
        (None, Duration::ZERO)
    }
}

impl Carrier {
    pub fn new(gfx: &Gfx, glass: &Glass) -> Result<Carrier> {
        let visual = gfx.compositor.CreateContainerVisual()?;
        visual.Children()?.InsertAtTop(&glass.root)?;
        glass.rest(&visual.cast()?)?;
        Ok(Carrier { visual, gone: Cell::new(None) })
    }
    /// Out of sight, at once.
    pub fn stow(&self) -> Result<()> {
        self.gone.set(Some(Instant::now()));
        fade(&self.visual, None, 0.0, Duration::ZERO, Duration::ZERO)
    }
    /// Come from there to where it belongs. If it has not quite left yet, it just turns around.
    pub fn enter(&self, from: Away, on: Option<Spring>, after: Duration, time: Duration) -> Result<()> {
        let (start, after) = enter_plan(self.gone.take(), Instant::now(), from, after);
        go(&self.visual, h!("Offset.X"), start.map(|a| a.x), 0.0, on, after)?;
        go(&self.visual, h!("Offset.Y"), start.map(|a| a.y), 0.0, on, after)?;
        scale(&self.visual, start.map(|a| a.scale), 1.0, on, after)?;
        fade(&self.visual, start.map(|_| 0.0), 1.0, time, after)
    }
    /// Go there and disappear.
    pub fn leave(&self, to: Away, on: Option<Spring>, after: Duration, time: Duration) -> Result<()> {
        self.gone.set(Some(Instant::now() + after + time));
        go(&self.visual, h!("Offset.X"), None, to.x, on, after)?;
        go(&self.visual, h!("Offset.Y"), None, to.y, on, after)?;
        scale(&self.visual, None, to.scale, on, after)?;
        fade(&self.visual, None, 0.0, time, after)
    }
}

/// Round light, fading towards its rim.
fn light(c: &Compositor, col: Color) -> Result<CompositionRadialGradientBrush> {
    let b = c.CreateRadialGradientBrush()?;
    for (at, k) in [(0.0, 1.0), (0.35, 0.62), (0.7, 0.18), (1.0, 0.0)] {
        b.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, ui_color(col.alpha(col.a * k)))?)?;
    }
    Ok(b)
}

/// Something in the air above everything else, with its shadow. `w` and `h` as they are on the screen.
fn afloat(gfx: &Rc<Gfx>, w: f32, h: f32, k: f32, draw: impl Fn(&mut Painter)) -> Result<ContainerVisual> {
    let c = &gfx.compositor;
    let l = gfx.layer()?;
    l.paint(w / k, h / k, k, draw)?;
    let shadow = c.CreateDropShadow()?;
    shadow.SetMask(l.brush())?;
    shadow.SetBlurRadius(26.0 * k)?;
    shadow.SetOffset(Vector3 { X: 0.0, Y: 8.0 * k, Z: 0.0 })?;
    shadow.SetOpacity(0.45)?;
    l.visual.SetShadow(&shadow)?;
    let v = c.CreateContainerVisual()?;
    v.Children()?.InsertAtTop(&l.visual)?;
    Ok(v)
}

/// What hangs on the pointer while it is dragged. It leans back from the way it goes.
pub struct Held {
    /// Its origin is the pointer.
    pub root: ContainerVisual,
    body: ContainerVisual,
}
impl Held {
    /// `grip` is the place in the picture the pointer has it by.
    pub fn new(gfx: &Rc<Gfx>, b: &Bitmap, (w, h): (f32, f32), grip: (f32, f32), k: f32, spring: Option<Spring>) -> Result<Held> {
        let body = afloat(gfx, w, h, k, |p| p.image(b, p.area(), 0.0, 1.0))?;
        body.SetCenterPoint(Vector3 { X: grip.0, Y: grip.1, Z: 0.0 })?;
        body.SetOffset(Vector3 { X: -grip.0, Y: -grip.1, Z: 0.0 })?;
        // The place below it can still be made out.
        body.SetOpacity(0.92)?;
        if spring.is_some() {
            scale(&body, Some(1.18), 1.0, spring, Duration::ZERO)?;
        }
        let root = gfx.compositor.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&body)?;
        Ok(Held { root, body })
    }
    pub fn at(&self, x: f32, y: f32) -> Result<()> {
        self.root.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })
    }
    pub fn lean(&self, degrees: f32, spring: Option<Spring>) -> Result<()> {
        go(&self.body, h!("RotationAngleInDegrees"), None, degrees, spring, Duration::ZERO)
    }
    /// It goes into what it was dropped on.
    pub fn leave(&self, spring: Option<Spring>, time: Duration) -> Result<()> {
        scale(&self.body, None, 0.35, spring, Duration::ZERO)?;
        fade(&self.body, None, 0.0, time, Duration::ZERO)
    }
}

/// A picture that flies from one place to another and shrinks on the way. `from` and `to` have the
/// same shape. A `fresh` one pops up where it starts. It is gone when `time` is over.
#[allow(clippy::too_many_arguments)]
pub fn fly(gfx: &Rc<Gfx>, b: &Bitmap, k: f32, from: Rect, to: Rect, radius: f32, fresh: bool, time: Duration) -> Result<ContainerVisual> {
    let c = &gfx.compositor;
    // It lands with the corners of the place it lands on.
    let q = radius * from.w / to.w.max(1.0);
    let v = afloat(gfx, from.w, from.h, k, |p| {
        let a = p.area();
        p.image(b, a, q / k, 1.0);
        p.stroke(a, q / k, 1.0, Color::WHITE.alpha(0.28));
    })?;
    // The way starts slowly and ends fast on one axis, the other way round on the other: a curve.
    let ease = |a: (f32, f32), b: (f32, f32)| c.CreateCubicBezierEasingFunction(Vector2 { X: a.0, Y: a.1 }, Vector2 { X: b.0, Y: b.1 });
    let (pop, side, down) = (ease((0.2, 0.9), (0.3, 1.0))?, ease((0.5, 0.0), (0.3, 1.0))?, ease((0.6, -0.12), (0.45, 1.0))?);
    let small = to.w / from.w.max(1.0);
    let keys = |name: &HSTRING, start: f32, there: f32, end: f32, on: &CubicBezierEasingFunction| -> Result<()> {
        let a = c.CreateScalarKeyFrameAnimation()?;
        if fresh {
            a.InsertKeyFrame(0.0, start)?;
            a.InsertKeyFrameWithEasingFunction(0.24, there, &pop)?;
        } else {
            a.InsertKeyFrame(0.0, there)?;
        }
        a.InsertKeyFrameWithEasingFunction(1.0, end, on)?;
        a.SetDuration(span(time))?;
        v.StartAnimation(name, &a)
    };
    let (x, y) = (from.cx() - from.w * 0.35, from.cy() - from.h * 0.35);
    keys(h!("Offset.X"), x, from.x, to.x, &side)?;
    keys(h!("Offset.Y"), y, from.y, to.y, &down)?;
    keys(h!("Scale.X"), 0.7, 1.0, small, &side)?;
    keys(h!("Scale.Y"), 0.7, 1.0, small, &side)?;
    if fresh {
        let a = c.CreateScalarKeyFrameAnimation()?;
        [(0.0, 0.0), (0.12, 1.0), (1.0, 1.0)].iter().try_for_each(|(t, o)| a.InsertKeyFrame(*t, *o))?;
        a.SetDuration(span(time))?;
        v.StartAnimation(h!("Opacity"), &a)?;
    }
    Ok(v)
}

/// Light that spreads from the point of a click inside a rounded place. Stays for `time`.
pub fn bloom(gfx: &Gfx, r: Rect, radius: f32, at: (f32, f32), col: Color, time: Duration) -> Result<ContainerVisual> {
    let c = &gfx.compositor;
    let spot = c.CreateContainerVisual()?;
    spot.SetOffset(Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
    spot.SetSize(Vector2 { X: r.w, Y: r.h })?;
    let geo = c.CreateRoundedRectangleGeometry()?;
    geo.SetSize(Vector2 { X: r.w, Y: r.h })?;
    let q = radius.min(r.w / 2.0).min(r.h / 2.0);
    geo.SetCornerRadius(Vector2 { X: q, Y: q })?;
    spot.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;
    let (x, y) = (at.0 - r.x, at.1 - r.y);
    // As far as the furthest corner.
    let reach = x.max(r.w - x).hypot(y.max(r.h - y)) * 1.35;
    let v = c.CreateSpriteVisual()?;
    v.SetSize(Vector2 { X: reach * 2.0, Y: reach * 2.0 })?;
    v.SetOffset(Vector3 { X: x - reach, Y: y - reach, Z: 0.0 })?;
    v.SetCenterPoint(Vector3 { X: reach, Y: reach, Z: 0.0 })?;
    v.SetBrush(&light(c, col)?)?;
    spot.Children()?.InsertAtTop(&v)?;
    crate::glass::zoom(&v, Some(0.12), 1.0, time)?;
    shine(&v, &[(0.0, 0.7), (0.15, 1.0), (0.4, 0.75), (1.0, 0.0)], time)?;
    Ok(spot)
}
/// Brightness over time.
fn shine(v: &SpriteVisual, keys: &[(f32, f32)], time: Duration) -> Result<()> {
    let a = v.Compositor()?.CreateScalarKeyFrameAnimation()?;
    keys.iter().try_for_each(|(t, k)| a.InsertKeyFrame(*t, *k))?;
    a.SetDuration(span(time))?;
    v.StartAnimation(h!("Opacity"), &a)
}

// A short-lived meniscus between two circular ends. The distance field fades
// inside each end so it needs neither a second desktop sample nor a shadow.
fn neck(w: u32, h: u32, gap: f32) -> Rc<Bitmap> {
    let r = h as f32 * 0.5;
    let center = r + gap * 0.5;
    let blend = 1.48 * r;
    let mut bytes = Vec::with_capacity((w * h * 4) as usize);
    for j in 0..h {
        let y = j as f32 + 0.5 - r;
        for i in 0..w {
            let x = (i as f32 + 0.5 - w as f32 * 0.5).abs();
            let a = (center - x).hypot(y) - r;
            let b = (center + x).hypot(y) - r;
            let d = a - (blend - (a - b).abs()).max(0.).powi(2) / (4. * blend);
            let taper = ((w as f32 * 0.5 - x) / (0.62 * r)).min(1.);
            let lip = (1. - d.abs() / 1.45).max(0.);
            let light = (0.12 + 0.085 * y / r + lip * 0.59).clamp(0., 0.9);
            let alpha = 255. * (0.5 - d).clamp(0., 1.) * taper * (0.64 - 0.18 * y / r);
            bytes.extend_from_slice(&[(alpha * (light + 0.055)) as u8, (alpha * (light + 0.026)) as u8, (alpha * light) as u8, alpha as u8]);
        }
    }
    Bitmap::new(w, h, bytes)
}

/// Layer behind the two neighbouring islands. Their input masks stay separate.
pub fn join(gfx: &Rc<Gfx>, left: Rect, right: Rect, arriving: bool, time: Duration) -> Result<ContainerVisual> {
    let gap = right.x - left.right();
    let h = left.h.min(right.h).round().max(2.) as u32;
    let w = (h as f32 * 1.32).ceil() as u32;
    let b = neck(w, h, gap);
    let layer = gfx.layer()?;
    layer.paint(w as f32, h as f32, 1., |p| p.image(&b, p.area(), 0., 1.))?;
    let v = gfx.compositor.CreateContainerVisual()?;
    v.Children()?.InsertAtTop(&layer.visual)?;
    let mid = Vector3 { X: w as f32 * 0.5, Y: h as f32 * 0.5, Z: 0. };
    v.SetCenterPoint(mid)?;
    v.SetOffset(Vector3 { X: (left.right() + right.x) * 0.5 - mid.X, Y: (left.cy() + right.cy()) * 0.5 - mid.Y, Z: 0. })?;
    let peak = if arriving { 0.32 } else { 0.56 };
    let soft = crate::glass::ease(&gfx.compositor)?;
    let a = gfx.compositor.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(0., if arriving { 0.72 } else { 0.08 })?;
    a.InsertKeyFrameWithEasingFunction(peak, 1., &soft)?;
    a.InsertKeyFrameWithEasingFunction(1., 0.04, &soft)?;
    a.SetDuration(span(time))?;
    v.StartAnimation(h!("Scale.Y"), &a)?;
    shine(&layer.visual, &[(0., 0.), (peak, 0.92), (0.76, 0.64), (1., 0.)], time)?;
    Ok(v)
}

#[test]
fn liquid_neck_is_symmetric_premultiplied_and_feathered() {
    for (w, h, gap) in [(50, 38, 8.), (99, 75, 12.)] {
        let b = neck(w, h, gap);
        let pixel = |x: u32, y: u32| b.bgra.as_chunks::<4>().0[(y * w + x) as usize];
        assert!(pixel(w / 2, h / 2)[3] > 100);
        assert_eq!(pixel(w / 2, 0), [0; 4]);
        assert!(pixel(0, h / 2)[3] < 10);
        for y in 0..h {
            for x in 0..w {
                let p = pixel(x, y);
                assert_eq!(p, pixel(w - 1 - x, y));
                assert!(p[..3].iter().all(|&c| c <= p[3]));
            }
        }
    }
}

#[test]
fn carrier_reverses_mid_exit_without_resetting_to_away() {
    let t0 = Instant::now();
    let t1 = t0 + Duration::from_millis(20);
    let from = Away { x: 12.0, y: -76.0, scale: 0.72 };
    let delay = Duration::from_millis(45);
    assert_eq!(enter_plan(Some(t1 + Duration::from_millis(80)), t1, from, delay), (None, Duration::ZERO));
    assert_eq!(enter_plan(None, t1, from, delay), (None, Duration::ZERO));
    assert_eq!(enter_plan(Some(t1), t1, from, delay), (Some(from), delay));
    assert_eq!(enter_plan(Some(t0), t1, from, delay), (Some(from), delay));
}
