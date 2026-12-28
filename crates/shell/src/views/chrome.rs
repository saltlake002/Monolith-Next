//! Shared obsidian-to-liquid-glass visual primitives used across all desktop surfaces.
use crate::state::Act;
use crate::ui::{Role, Ui};
use smooth_core::color::{rgb, Color};
use smooth_core::{rect, Rect};

/// Concentric radius helper for inner crystal platters inside top-anchored sheets.
pub const R_PLATTER: f32 = 18.0;

/// Luminous primary ink across both upper OLED obsidian and lower clear Liquid Glass zones.
pub const INK_PRIMARY: Color = Color::WHITE;

#[inline]
pub fn ink_secondary() -> Color {
    Color::WHITE.alpha(0.78)
}

#[inline]
pub fn ink_faint() -> Color {
    Color::WHITE.alpha(0.62)
}

#[inline]
pub fn ink_live() -> Color {
    rgb(0x34d399)
}

#[inline]
pub fn ink_warn() -> Color {
    rgb(0xfbbf24)
}

#[inline]
pub fn ink_bad() -> Color {
    rgb(0xf87171)
}

/// Crisp floating white typography with micro-elevation shadow for legibility on any backdrop.
pub fn ltext(ui: &Ui, s: &str, r: Rect, size: f32, weight: u16, col: Color) {
    let back = Color::BLACK.alpha(0.42 * col.a);
    ui.text(s, r.offset(0.0, 0.75), size, weight, back);
    ui.text(s, r, size, weight, col);
}

pub fn lright(ui: &Ui, s: &str, r: Rect, size: f32, weight: u16, col: Color) {
    let back = Color::BLACK.alpha(0.42 * col.a);
    ui.right(s, r.offset(0.0, 0.75), size, weight, back);
    ui.right(s, r, size, weight, col);
}

pub fn lcenter(ui: &Ui, s: &str, r: Rect, size: f32, weight: u16, col: Color) {
    let back = Color::BLACK.alpha(0.42 * col.a);
    ui.center(s, r.offset(0.0, 0.75), size, weight, back);
    ui.center(s, r, size, weight, col);
}

pub fn licon(ui: &Ui, glyph: char, r: Rect, size: f32, col: Color) {
    let back = Color::BLACK.alpha(0.38 * col.a);
    ui.p.icon(glyph, r.offset(0.0, 0.7), size, back);
    ui.p.icon(glyph, r, size, col);
}

/// Luminous liquid jewel indicator orb.
pub fn orb(ui: &Ui, cx: f32, cy: f32, col: Color, active: bool) {
    if active {
        ui.p.circle(cx, cy, 7.2, col.alpha(0.24));
        ui.p.circle(cx, cy, 3.6, col);
        ui.p.circle(cx - 1.0, cy - 1.0, 1.0, Color::WHITE.alpha(0.80));
    } else {
        ui.p.circle(cx, cy, 5.8, col.alpha(0.16));
        ui.p.circle(cx, cy, 2.9, col.alpha(0.88));
    }
}

/// Depth-adaptive frosted-crystal platter:
/// - Upper obsidian zone: quiet dark charcoal pill with subtle specular top rim.
/// - Lower clear Liquid Glass zone: floating frosted crystal cushion with optical contrast floor.
pub fn platter(ui: &Ui, r: Rect, radius: f32) {
    let area_h = ui.p.area().h.max(1.0);
    let vy = (r.cy() / area_h).clamp(0.0, 1.0);
    let lower = ((vy - 0.25) / 0.65).clamp(0.0, 1.0);
    let w = Color::WHITE;
    let b = rgb(0x0a0c10);

    if lower > 0.05 {
        ui.p.stroke_gradient(r.inset(-0.5, -0.5), radius + 0.5, 1.1, &[(0.0, b.alpha(0.0)), (0.45, b.alpha(0.04 * lower)), (1.0, b.alpha(0.24 * lower))], false);
    }
    if lower > 0.10 {
        ui.p.fill(r, radius, b.alpha(0.10 * lower));
    }
    let hi = 0.070 + 0.050 * lower;
    let lo = 0.035 + 0.040 * lower;
    ui.p.fill_gradient(r, radius, &[(0.0, w.alpha(hi)), (1.0, w.alpha(lo))], false);

    let rim_top = 0.095 + 0.075 * lower;
    let rim_mid = 0.025 + 0.030 * lower;
    let rim_bot = 0.050 + 0.075 * lower;
    ui.p.stroke_gradient(r, radius, 0.85, &[(0.0, w.alpha(rim_top)), (0.32, w.alpha(rim_top * 0.45)), (0.55, w.alpha(rim_mid)), (0.84, w.alpha(rim_bot * 0.65)), (1.0, w.alpha(rim_bot))], true);
}

/// Tactile circular crystal button.
pub fn glass_circle_btn(ui: &mut Ui, r: Rect, glyph: char, size: f32, label: &str, prominent: bool, act: Act) {
    let area_h = ui.p.area().h.max(1.0);
    let lower = ((r.cy() / area_h - 0.20) / 0.70).clamp(0.0, 1.0);
    let rad = r.h * 0.5;
    let w = Color::WHITE;
    let b = rgb(0x0a0c10);

    if lower > 0.1 {
        ui.p.fill(r, rad, b.alpha(0.18 * lower));
    }
    let (hi, lo) = if prominent { (0.20 + 0.06 * lower, 0.10 + 0.05 * lower) } else { (0.115 + 0.045 * lower, 0.075 + 0.035 * lower) };
    ui.p.fill_gradient(r, rad, &[(0.0, w.alpha(hi)), (1.0, w.alpha(lo))], false);
    let rim_hi = if prominent { 0.34 } else { 0.11 + 0.16 * lower };
    let rim_lo = if prominent { 0.18 } else { 0.06 + 0.12 * lower };
    ui.p.stroke_gradient(r, rad, 0.9, &[(0.0, w.alpha(rim_hi)), (0.52, w.alpha(0.04)), (1.0, w.alpha(rim_lo))], true);

    let fg = if prominent { INK_PRIMARY } else { INK_PRIMARY.alpha(0.88) };
    licon(ui, glyph, r, size, fg);
    ui.spot(r, label, rad, act);
}

/// Recessed smoked-glass groove for sliders, badges, and icon wells.
pub fn recessed_well(ui: &Ui, r: Rect, radius: f32) {
    let w = Color::WHITE;
    let b = Color::BLACK;
    ui.p.fill(r, radius, b.alpha(0.30));
    ui.p.stroke_gradient(r, radius, 0.9, &[(0.0, b.alpha(0.24)), (0.5, w.alpha(0.05)), (1.0, w.alpha(0.16))], false);
}

/// Compact frosted crystal action tile for the Control Center quick-action dock.
pub fn glass_action_tile(ui: &mut Ui, r: Rect, glyph: char, label: &str, active: bool, act: Act) {
    let rad = 14.0;
    platter(ui, r, rad);
    let fg = if active { INK_PRIMARY } else { INK_PRIMARY.alpha(0.55) };
    let mut inner = r.inset(6.0, 5.0);
    let icon_r = inner.cut_top(19.0);
    licon(ui, glyph, icon_r, 14.5, fg);
    lcenter(ui, label, inner, 11.0, 600, if active { INK_PRIMARY.alpha(0.86) } else { ink_faint() });
    ui.spot(r, label, rad, act);
}

/// Pill-shaped crystal toggle chip (e.g. Auto scene, hardware section switcher).
pub fn glass_chip(ui: &mut Ui, r: Rect, label: &str, selected: bool, dot: Option<Color>, act: Act) {
    let rad = r.h * 0.5;
    let w = Color::WHITE;
    if selected {
        ui.p.fill_gradient(r, rad, &[(0.0, w.alpha(0.20)), (1.0, w.alpha(0.09))], false);
        ui.p.stroke_gradient(r, rad, 0.9, &[(0.0, w.alpha(0.38)), (1.0, w.alpha(0.16))], true);
    } else {
        recessed_well(ui, r, rad);
    }
    if let Some(col) = dot.filter(|_| selected) {
        let mut inner = r.inset(10.0, 0.0);
        let d = inner.cut_left(12.0);
        ui.p.circle(d.cx(), d.cy(), 4.6, col.alpha(0.24));
        ui.p.circle(d.cx(), d.cy(), 3.0, col);
        lcenter(ui, label, inner, 12.0, 600, INK_PRIMARY);
    } else {
        lcenter(ui, label, r, 12.0, if selected { 600 } else { 500 }, if selected { INK_PRIMARY } else { ink_secondary() });
    }
    ui.spot(r, label, rad, act).role = Role::Radio(selected);
}

/// Thin hairline divider matching the obsidian crystal rim.
pub fn divider(ui: &Ui, r: Rect) {
    ui.p.fill(rect(r.x, r.y, r.w, 1.0), 0.0, Color::WHITE.alpha(0.11));
}
