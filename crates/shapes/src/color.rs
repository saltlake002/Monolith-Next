//! Monochrome Obsidian-to-Liquid-Glass colour palette and colour helpers.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn rgb(hex: u32) -> Color {
    Color { r: ((hex >> 16) & 255) as f32 / 255.0, g: ((hex >> 8) & 255) as f32 / 255.0, b: (hex & 255) as f32 / 255.0, a: 1.0 }
}

impl Color {
    pub const WHITE: Color = rgb(0xffffff);
    pub const BLACK: Color = rgb(0);
    pub const fn alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Color { r: m(self.r, o.r), g: m(self.g, o.g), b: m(self.b, o.b), a: m(self.a, o.a) }
    }
    pub fn luminance(self) -> f32 {
        let f = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        0.2126 * f(self.r) + 0.7152 * f(self.g) + 0.0722 * f(self.b)
    }
    pub fn contrast(self, o: Color) -> f32 {
        let (a, b) = (self.luminance(), o.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    pub fn hex(self) -> String {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", q(self.r), q(self.g), q(self.b))
    }
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().trim_start_matches('#');
        (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten().map(rgb)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub card: Color,
    /// Buttons and the empty part of sliders, rings and switches.
    pub track: Color,
    /// What fields and pickers sit in, and what lies on top there: the chosen item.
    pub well: Color,
    pub raised: Color,
    /// Under the pointer.
    pub glow: Color,
    pub line: Color,
    /// Monochrome crystal-white emphasis ink/fill (switches, sliders, primary CTAs, active rings).
    pub accent: Color,
    pub on_accent: Color,
    /// Glass tint, top and bottom.
    pub tint: (Color, Color),
    /// The opaque fallback when Windows' transparency effects are off.
    pub solid: Color,
    pub rim: Color,
    /// Semantic status signals only (live/connected, attention/warning, error/overload).
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
}

impl Palette {
    pub fn new(strength: f32) -> Self {
        let strength = strength.clamp(0.3, 0.95);
        let base = rgb(0x0c0d10);
        let deep = rgb(0x07080a);
        Self {
            text: rgb(0xf6f6f8),
            dim: Color::WHITE.alpha(0.70),
            faint: Color::WHITE.alpha(0.46),
            card: Color::WHITE.alpha(0.07),
            track: Color::WHITE.alpha(0.14),
            well: Color::WHITE.alpha(0.065),
            raised: Color::WHITE.alpha(0.18),
            glow: Color::WHITE.alpha(0.07),
            line: Color::WHITE.alpha(0.10),
            accent: rgb(0xf5f5f7),
            on_accent: rgb(0x090b10),
            tint: (base.alpha(strength), deep.alpha((strength + 0.08).min(0.97))),
            solid: rgb(0x0e0f12),
            rim: Color::WHITE.alpha(0.16),
            good: rgb(0x4ade80),
            warn: rgb(0xfbbf24),
            bad: rgb(0xf87171),
        }
    }

    /// Smoked obsidian contrast floor for live Liquid Glass surfaces so luminous white typography
    /// stays effortless even when bright white windows pass behind the clear lower glass zone.
    pub fn on_glass(mut self) -> Self {
        self.card = rgb(0x0c0e13).alpha(0.60);
        self.well = rgb(0x090b10).alpha(0.68);
        self.track = rgb(0x282b33).alpha(0.68);
        self.raised = Color::WHITE.alpha(0.24);
        self.dim = Color::WHITE.alpha(0.84);
        self.faint = Color::WHITE.alpha(0.64);
        self.line = Color::WHITE.alpha(0.16);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_parse_round_trip() {
        for c in [0x000000, 0xf5f5f7, 0x38bdf8, 0xd76689, 0xffffff] {
            let parsed = Color::parse(&rgb(c).hex()).unwrap();
            assert_eq!(parsed.hex(), rgb(c).hex());
        }
        assert_eq!(Color::parse("nope"), None);
    }

    #[test]
    fn monochrome_palette_has_high_contrast_on_solid_and_live_glass() {
        let p = Palette::new(0.62);
        assert!(p.text.contrast(p.solid) > 14.0);
        assert!(p.on_accent.contrast(p.accent) > 15.0);
        assert!(p.accent.contrast(rgb(0x020305)) > 15.0);

        let g = p.on_glass();
        assert!(g.card.luminance() < 0.05 && g.card.a >= 0.3);
        assert!(g.well.luminance() < 0.05 && g.well.a >= 0.3);
        assert!(g.text.contrast(rgb(0x020305)) > 15.0);
    }
}
