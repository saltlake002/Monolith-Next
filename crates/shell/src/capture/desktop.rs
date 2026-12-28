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
            let p = if i == 0 {
                &first.0
            } else {
                extra = freeze(m)?;
                &extra.0
            };
            if p.w != m.w as u32 || p.h != m.h as u32 {
                return Err(windows::core::Error::empty());
            }
            let r = self.local(m);
            for (y, row) in p.bgra.chunks_exact(m.w as usize * 4).enumerate() {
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
        let Some(index) = screens.iter().position(|m| m == first) else { return self.capture.cancel(false) };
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
            let frame = layout.extend(&ed.frame, window::freeze);
            if wins::foreground() != handle || !layout.matches(&util::monitors()) {
                return self.capture.cancel(false);
            }
            if let Ok(frame) = frame {
                if self.capture.open(layout, frame, before, self.gfx.clone()).is_ok() {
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
}
