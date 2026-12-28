//! Physical-pixel layout. A different DPI changes only UI metrics, never source pixels.
use super::*;

pub(super) struct Layout {
    pub(super) bounds: Area,
    pub(super) outputs: Vec<Monitor>,
}
impl Layout {
    pub(super) fn new(outputs: Vec<Monitor>) -> Option<Self> {
        let first = outputs.first()?;
        let (mut x, mut y, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
        for m in &outputs {
            if m.w < 2 || m.h < 2 {
                return None;
            }
            x = x.min(m.x);
            y = y.min(m.y);
            right = right.max(m.x.checked_add(m.w)?);
            bottom = bottom.max(m.y.checked_add(m.h)?);
        }
        let (w, h) = (right.checked_sub(x)?, bottom.checked_sub(y)?);
        if w > 16384 || h > 16384 || w as usize * h as usize > MAX_BYTES / 4 {
            return None;
        }
        Some(Self { bounds: Area { x, y, w, h }, outputs })
    }
    pub(super) fn matches(&self, current: &[Monitor]) -> bool {
        (self.outputs.len() == 1 || current.len() == self.outputs.len()) && self.outputs.iter().all(|m| current.contains(m))
    }
    pub(super) fn local(&self, m: &Monitor) -> Area {
        Area { x: m.x - self.bounds.x, y: m.y - self.bounds.y, w: m.w, h: m.h }
    }
    pub(super) fn screen(&self, a: Area) -> (Area, f32) {
        let mut best = (self.local(&self.outputs[0]), self.outputs[0].scale);
        let mut max = 0;
        for m in &self.outputs {
            let r = self.local(m);
            let n = a.overlap(r);
            if n > max {
                max = n;
                best = (r, m.scale)
            }
        }
        best
    }
    pub(super) fn under_pointer(&self, (x, y): Point) -> Area {
        let p = (x - self.bounds.x, y - self.bounds.y);
        self.outputs.iter().map(|m| self.local(m)).find(|r| r.contains(p)).unwrap_or_else(|| self.local(&self.outputs[0]))
    }

    // Keep the initially frozen output. Newly requested screens are read once, only
    // after Tab. Gaps in staggered desktop layouts stay opaque black.
    fn extend(&self, first: &FrozenFrame, mut freeze: impl FnMut(&Monitor) -> windows::core::Result<FrozenFrame>) -> windows::core::Result<FrozenFrame> {
        let (w, h) = (self.bounds.w as usize, self.bounds.h as usize);
        let mut bgra = [0, 0, 0, 255].repeat(w * h);
        for (i, m) in self.outputs.iter().enumerate() {
            let extra;
            let frame = if i == 0 {
                first
            } else {
                extra = freeze(m)?;
                &extra
            };
            if !frame.fits(m.w, m.h) {
                return Err(windows::core::Error::empty());
            }
            let r = self.local(m);
            for (y, row) in frame.0.bgra.chunks_exact(m.w as usize * 4).enumerate() {
                let start = ((r.y as usize + y) * w + r.x as usize) * 4;
                bgra[start..start + row.len()].copy_from_slice(row);
            }
        }
        Ok(FrozenFrame(Pixels { w: w as u32, h: h as u32, bgra }))
    }
}
impl Area {
    pub(super) fn overlap(self, b: Area) -> i32 {
        let w = (self.x + self.w).min(b.x + b.w) - self.x.max(b.x);
        let h = (self.y + self.h).min(b.y + b.h) - self.y.max(b.y);
        w.max(0) * h.max(0)
    }
}
impl App {
    pub(super) fn extend_capture(&mut self) {
        let Some(ed) = self.capture.editor.as_ref() else { return };
        if ed.drag.is_some() || ed.selection.valid() || ed.layout.outputs.len() != 1 || wins::foreground() != ed.window.0 {
            return;
        }
        let first = &ed.layout.outputs[0];
        let mut screens = util::monitors();
        let Some(index) = screens.iter().position(|m| m == first) else { return self.cancel_capture(false) };
        screens.swap(0, index);
        let allowed = screens.iter().all(|m| {
            self.desktop().available(m.id)
                && (self.run.screens == 0 || self.screen(m.id).is_some())
                && !self.st.wins.iter().find(|w| w.monitor == m.id && !w.minimized).is_some_and(|w| wins::fullscreen(w.hwnd) == Some(m.id))
        });
        let message = if !allowed || screens.len() < 2 {
            "没有可加入的屏幕，仍可在当前屏幕截图"
        } else if let Some(layout) = Layout::new(screens) {
            let before = ed.before;
            let handle = ed.window.0;
            let snap_targets = ed.snap_targets.clone();
            let frame = layout.extend(&ed.frame, window::freeze);
            if wins::foreground() != handle || !layout.matches(&util::monitors()) {
                return self.cancel_capture(false);
            }
            if let Ok(frame) = frame {
                if self.capture.open(layout, frame, before, self.gfx.clone(), snap_targets, &self.link).is_ok() {
                    return;
                }
            }
            "跨屏冻结失败，请在当前屏幕截图"
        } else {
            "跨屏画面过大，请在当前屏幕截图"
        };
        if let Some(ed) = self.capture.editor.as_mut() {
            ed.error = Some(message);
            ed.paint();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> Vec<Monitor> {
        let m = Monitor { id: 1, name: "a".into(), x: 0, y: 0, w: 4, h: 3, scale: 1., primary: true };
        vec![m.clone(), Monitor { id: 2, x: -4, y: -1, scale: 1.5, primary: false, ..m }]
    }
    #[test]
    fn mixed_dpi_keeps_exact_pixels_and_gaps_and_only_reads_added_outputs() {
        let l = Layout::new(pair()).unwrap();
        let pixels = |v| FrozenFrame(Pixels { w: 4, h: 3, bgra: [v, 0, 0, 255].repeat(12) });
        let mut calls = 0;
        let f = l
            .extend(&pixels(7), |m| {
                calls += 1;
                assert_eq!(m.id, 2);
                Ok(pixels(11))
            })
            .unwrap();
        assert_eq!(calls, 1);
        let a = Area { x: 3, y: 0, w: 2, h: 4 };
        assert_eq!(f.crop(a).unwrap().0.bgra.as_chunks::<4>().0.iter().map(|p| p[0]).collect::<Vec<_>>(), [11, 0, 11, 7, 11, 7, 0, 7]);
        assert_eq!(l.under_pointer((-1, 0)), Area { x: 0, y: 0, w: 4, h: 3 });
        assert_eq!(l.screen(Area { x: 0, y: 0, w: 5, h: 3 }).1, 1.5);
        let mut changed = pair();
        changed[1].scale = 2.;
        assert!(!l.matches(&changed));
        assert!(!l.matches(&pair()[..1]));
    }
    #[test]
    fn huge_or_overflowing_virtual_desktops_are_rejected_before_allocating() {
        for x in [i32::MAX, i32::MIN, -17000] {
            let mut monitors = pair();
            monitors[1].x = x;
            assert!(Layout::new(monitors).is_none());
        }
    }

    fn pattern(m: &Monitor) -> FrozenFrame {
        let mut bgra = Vec::with_capacity((m.w * m.h * 4) as usize);
        for y in 0..m.h {
            for x in 0..m.w {
                bgra.extend_from_slice(&[m.id as u8, x as u8, y as u8, 255]);
            }
        }
        FrozenFrame(Pixels { w: m.w as u32, h: m.h as u32, bgra })
    }

    #[test]
    fn negative_origin_three_output_gaps_preserve_exact_pixels_and_routing() {
        let m0 = Monitor { id: 10, name: "m0".into(), x: 0, y: 0, w: 6, h: 5, scale: 1., primary: true };
        let m1 = Monitor { id: 11, name: "m1".into(), x: -10, y: -2, w: 6, h: 6, scale: 1.5, primary: false };
        let m2 = Monitor { id: 12, name: "m2".into(), x: 8, y: 3, w: 8, h: 6, scale: 2., primary: false };
        let layout = Layout::new(vec![m0.clone(), m1.clone(), m2.clone()]).unwrap();
        assert_eq!(layout.bounds, Area { x: -10, y: -2, w: 26, h: 11 });
        let (r0, r1, r2) = (layout.local(&m0), layout.local(&m1), layout.local(&m2));
        assert_eq!(r0, Area { x: 10, y: 2, w: 6, h: 5 });
        assert_eq!(r1, Area { x: 0, y: 0, w: 6, h: 6 });
        assert_eq!(r2, Area { x: 18, y: 5, w: 8, h: 6 });

        let mut frozen_ids = Vec::new();
        let frame = layout
            .extend(&pattern(&m0), |m| {
                frozen_ids.push(m.id);
                Ok(pattern(m))
            })
            .unwrap();
        assert_eq!(frozen_ids, vec![11, 12]);

        // Cross-screen crop spanning m1, left gap, m0, right gap, and m2.
        let crop_area = Area { x: 4, y: 1, w: 16, h: 6 };
        let crop = frame.crop(crop_area).unwrap();
        let (mut seen_m0, mut seen_m1, mut seen_m2, mut seen_gap) = (0, 0, 0, 0);
        for cy in 0..crop_area.h {
            for cx in 0..crop_area.w {
                let (lx, ly) = (crop_area.x + cx, crop_area.y + cy);
                let i = ((cy as usize) * (crop.0.w as usize) + (cx as usize)) * 4;
                let got: [u8; 4] = crop.0.bgra[i..i + 4].try_into().unwrap();
                let expect = if r1.contains((lx, ly)) {
                    seen_m1 += 1;
                    [11, (lx - r1.x) as u8, (ly - r1.y) as u8, 255]
                } else if r0.contains((lx, ly)) {
                    seen_m0 += 1;
                    [10, (lx - r0.x) as u8, (ly - r0.y) as u8, 255]
                } else if r2.contains((lx, ly)) {
                    seen_m2 += 1;
                    [12, (lx - r2.x) as u8, (ly - r2.y) as u8, 255]
                } else {
                    seen_gap += 1;
                    [0, 0, 0, 255]
                };
                assert_eq!(got, expect, "mismatch at local ({lx}, {ly})");
            }
        }
        assert!(seen_m0 > 0 && seen_m1 > 0 && seen_m2 > 0 && seen_gap > 0);

        // Pointer routing in virtual desktop coordinates: inclusive bounds, exclusive edges, and gaps.
        assert_eq!(layout.under_pointer((-10, -2)), r1);
        assert_eq!(layout.under_pointer((-5, 3)), r1);
        assert_eq!(layout.under_pointer((-4, 0)), r0);
        assert_eq!(layout.under_pointer((-1, 2)), r0);
        assert_eq!(layout.under_pointer((0, 0)), r0);
        assert_eq!(layout.under_pointer((6, 2)), r0);
        assert_eq!(layout.under_pointer((8, 3)), r2);
        assert_eq!(layout.under_pointer((8, 2)), r0);
        assert_eq!(layout.under_pointer((15, 8)), r2);
        assert_eq!(layout.under_pointer((16, 8)), r0);

        // Dominant output selection: pure gap falls back, ties keep earlier output, strict majority switches.
        assert_eq!(layout.screen(Area { x: 6, y: 0, w: 4, h: 11 }), (r0, 1.));
        assert_eq!(layout.screen(Area { x: 4, y: 2, w: 8, h: 3 }), (r0, 1.));
        assert_eq!(layout.screen(Area { x: 3, y: 2, w: 8, h: 3 }), (r1, 1.5));
        assert_eq!(layout.screen(Area { x: 15, y: 5, w: 6, h: 2 }), (r2, 2.));
    }

    #[test]
    fn extend_propagates_errors_and_rejects_mismatched_frame_sizes() {
        let m0 = Monitor { id: 1, name: "a".into(), x: 0, y: 0, w: 4, h: 3, scale: 1., primary: true };
        let m1 = Monitor { id: 2, name: "b".into(), x: 4, y: 0, w: 4, h: 3, scale: 1.5, primary: false };
        let m2 = Monitor { id: 3, name: "c".into(), x: 8, y: 0, w: 4, h: 3, scale: 2., primary: false };
        let layout = Layout::new(vec![m0.clone(), m1.clone(), m2.clone()]).unwrap();

        let wrong_first = FrozenFrame(Pixels { w: 3, h: 3, bgra: [1, 2, 3, 255].repeat(9) });
        let mut calls = 0;
        assert!(layout
            .extend(&wrong_first, |_| {
                calls += 1;
                Ok(pattern(&m1))
            })
            .is_err());
        assert_eq!(calls, 0);

        let mut visited = Vec::new();
        assert!(layout
            .extend(&pattern(&m0), |m| {
                visited.push(m.id);
                Err(windows::core::Error::empty())
            })
            .is_err());
        assert_eq!(visited, vec![2]);

        visited.clear();
        assert!(layout
            .extend(&pattern(&m0), |m| {
                visited.push(m.id);
                Ok(FrozenFrame(Pixels { w: 4, h: 2, bgra: [9, 0, 0, 255].repeat(8) }))
            })
            .is_err());
        assert_eq!(visited, vec![2]);
    }

    #[test]
    fn mismatched_bgra_lengths_fail_before_copying_a_row() {
        let layout = Layout::new(pair()).unwrap();
        for len in [0, 47, 49, 64] {
            let broken = || FrozenFrame(Pixels { w: 4, h: 3, bgra: vec![0; len] });
            assert!(layout.extend(&broken(), |_| panic!("invalid initial frame")).is_err());
            assert!(layout.extend(&pattern(&layout.outputs[0]), |_| Ok(broken())).is_err());
        }
    }

    #[test]
    fn layout_new_enforces_minimum_dimensions_y_overflow_and_pixel_budget() {
        let base = Monitor { id: 1, name: "a".into(), x: 0, y: 0, w: 4, h: 4, scale: 1., primary: true };
        assert!(Layout::new(vec![]).is_none());
        for (w, h) in [(1, 4), (4, 1), (0, 4), (-2, 4), (4, -1)] {
            assert!(Layout::new(vec![Monitor { w, h, ..base.clone() }]).is_none());
        }
        for y in [i32::MAX, i32::MIN, -17000] {
            let mut monitors = pair();
            monitors[1].y = y;
            assert!(Layout::new(monitors).is_none());
        }
        assert!(Layout::new(vec![Monitor { w: 16384, h: 2, ..base.clone() }]).is_some());
        assert!(Layout::new(vec![Monitor { w: 16385, h: 2, ..base.clone() }]).is_none());
        assert!(Layout::new(vec![Monitor { w: 2, h: 16384, ..base.clone() }]).is_some());
        assert!(Layout::new(vec![Monitor { w: 2, h: 16385, ..base.clone() }]).is_none());

        assert!(Layout::new(vec![Monitor { w: 8192, h: 4096, ..base.clone() }]).is_some());
        assert!(Layout::new(vec![Monitor { w: 8192, h: 4097, ..base.clone() }]).is_none());

        // Two tiny monitors separated by a large gap still count against the virtual bounding box budget.
        let tiny_a = Monitor { id: 1, x: 0, y: 0, w: 2, h: 2, ..base.clone() };
        let tiny_ok = Monitor { id: 2, x: 8190, y: 4094, w: 2, h: 2, primary: false, ..base.clone() };
        let tiny_over = Monitor { y: 4095, ..tiny_ok.clone() };
        assert!(Layout::new(vec![tiny_a.clone(), tiny_ok]).is_some());
        assert!(Layout::new(vec![tiny_a, tiny_over]).is_none());
    }

    #[test]
    fn layout_matches_handles_reordering_single_vs_multi_and_geometry_changes() {
        let outputs = pair();
        let multi = Layout::new(outputs.clone()).unwrap();
        let reordered = vec![outputs[1].clone(), outputs[0].clone()];
        assert!(multi.matches(&reordered));

        let extra = Monitor { id: 3, name: "c".into(), x: 4, y: 0, w: 4, h: 3, scale: 1., primary: false };
        assert!(!multi.matches(&[outputs[0].clone(), outputs[1].clone(), extra.clone()]));

        let mut moved = outputs.clone();
        moved[1].x -= 1;
        assert!(!multi.matches(&moved));

        let mut resized = outputs.clone();
        resized[1].w += 1;
        assert!(!multi.matches(&resized));

        // A single-output capture stays valid when another monitor is attached, as long as its own output is intact.
        let single = Layout::new(vec![outputs[0].clone()]).unwrap();
        assert!(single.matches(&[outputs[1].clone(), outputs[0].clone()]));
        assert!(!single.matches(&[outputs[1].clone()]));
        let mut rescaled = outputs[0].clone();
        rescaled.scale = 1.25;
        assert!(!single.matches(&[rescaled]));
    }
}
