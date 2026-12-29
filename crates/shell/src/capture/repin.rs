//! Re-editing and saving pinned screenshots directly from their original `CommittedImage` pixels.
use super::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Deep obsidian studio backdrop (BGRA) used around centered pin pixels so the real desktop is
/// never captured or exposed.
const STUDIO_BG: [u8; 4] = [24, 20, 18, 255];

/// Bound concurrent background PNG saves so a slow disk cannot retain unbounded full-resolution
/// `Arc<CommittedImage>` buffers or WIC encoder allocations.
const MAX_SAVES_IN_FLIGHT: usize = 2;
static SAVES_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static SAVE_SEQ: AtomicU64 = AtomicU64::new(1);

enum CanvasError {
    Invalid,
    Oversized { iw: u32, ih: u32, mw: i32, mh: i32 },
    MonitorTooLarge,
    OutOfMemory,
}

struct SavePermit(&'static AtomicUsize);
impl SavePermit {
    fn try_acquire() -> Option<Self> {
        Self::try_acquire_in(&SAVES_IN_FLIGHT)
    }
    fn try_acquire_in(counter: &'static AtomicUsize) -> Option<Self> {
        // fetch_update is the name available on the workspace MSRV.
        #[allow(deprecated)]
        counter.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_SAVES_IN_FLIGHT).then_some(n + 1)).ok().map(|_| Self(counter))
    }
}
impl Drop for SavePermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Removes a hidden staging file automatically on exit or failure so no orphan `.tmp` remains.
struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Composes a single-monitor synthetic `FrozenFrame` with `src` centered at exact 1:1 pixels on a
/// dark studio backdrop (zero desktop capture). Rejects images larger than the target monitor
/// rather than silently cropping or downscaling.
fn compose_canvas(monitor: &Monitor, src: &Pixels) -> std::result::Result<(FrozenFrame, Area), CanvasError> {
    if src.w < 2 || src.h < 2 {
        return Err(CanvasError::Invalid);
    }
    let Some(src_bytes) = (src.w as usize).checked_mul(src.h as usize).and_then(|n| n.checked_mul(4)) else {
        return Err(CanvasError::Invalid);
    };
    if src.bgra.len() != src_bytes || src_bytes > MAX_BYTES {
        return Err(CanvasError::Invalid);
    }
    if monitor.w < 2 || monitor.h < 2 || monitor.w > 16384 || monitor.h > 16384 {
        return Err(CanvasError::MonitorTooLarge);
    }
    if src.w as i64 > monitor.w as i64 || src.h as i64 > monitor.h as i64 {
        return Err(CanvasError::Oversized { iw: src.w, ih: src.h, mw: monitor.w, mh: monitor.h });
    }
    let Some(canvas_pixels) = (monitor.w as usize).checked_mul(monitor.h as usize) else {
        return Err(CanvasError::MonitorTooLarge);
    };
    if canvas_pixels > MAX_BYTES / 4 {
        return Err(CanvasError::MonitorTooLarge);
    }
    let canvas_bytes = canvas_pixels * 4;
    let mut bgra = Vec::new();
    if bgra.try_reserve_exact(canvas_bytes).is_err() {
        return Err(CanvasError::OutOfMemory);
    }
    bgra.resize(canvas_bytes, 0);
    for px in bgra.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&STUDIO_BG);
    }

    let (iw, ih) = (src.w as i32, src.h as i32);
    let ox = (monitor.w - iw) / 2;
    let oy = (monitor.h - ih) / 2;
    let dst_stride = monitor.w as usize * 4;
    let src_stride = iw as usize * 4;
    let x_off = ox as usize * 4;
    for (y, row) in src.bgra.chunks_exact(src_stride).enumerate() {
        let start = (oy as usize + y) * dst_stride + x_off;
        bgra[start..start + src_stride].copy_from_slice(row);
    }
    let area = Area { x: ox, y: oy, w: iw, h: ih };
    Ok((FrozenFrame(Pixels { w: monitor.w as u32, h: monitor.h as u32, bgra }), area))
}

fn pictures_dir() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_CREATE, KF_FLAG_DEFAULT};
    let known = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_CREATE, None).or_else(|_| SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)) }
        .ok()
        .map(|p| unsafe { util::take(p) })
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    known.or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(|home| PathBuf::from(home).join("Pictures")))
}

fn candidate_name(stamp: &str, index: u32) -> String {
    if index == 0 {
        format!("Monolith {stamp}.png")
    } else {
        format!("Monolith {stamp}-{}.png", index + 1)
    }
}

/// Atomically publishes a staged PNG to a unique, non-existing filename in `dir`.
/// Uses `hard_link` first (O(1) atomic on NTFS, fails with `AlreadyExists` instead of overwriting)
/// and falls back to `File::create_new` + direct copy on filesystems without hard links.
fn publish_unique(staged: &Path, dir: &Path, stamp: &str) -> std::io::Result<PathBuf> {
    const MAX_NAME_TRIES: u32 = 1000;
    let mut hard_link_supported = true;
    for i in 0..=MAX_NAME_TRIES {
        let name = if i < MAX_NAME_TRIES { candidate_name(stamp, i) } else { format!("Monolith {stamp}-{}-{}.png", std::process::id(), SAVE_SEQ.fetch_add(1, Ordering::Relaxed)) };
        let dest = dir.join(name);
        if hard_link_supported {
            match std::fs::hard_link(staged, &dest) {
                Ok(()) => return Ok(dest),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => hard_link_supported = false,
            }
        }
        match std::fs::File::create_new(&dest) {
            Ok(mut out) => {
                let copy_res = (|| -> std::io::Result<()> {
                    let mut src = std::fs::File::open(staged)?;
                    std::io::copy(&mut src, &mut out)?;
                    std::io::Write::flush(&mut out)?;
                    Ok(())
                })();
                drop(out);
                match copy_res {
                    Ok(()) => return Ok(dest),
                    Err(e) => {
                        let _ = std::fs::remove_file(&dest);
                        return Err(e);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "exhausted unique filenames"))
}

fn write_unique_png(dir: &Path, stamp: &str, pixels: &Pixels) -> std::result::Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|_| "无法创建保存目录".to_string())?;
    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".monolith-save-{}-{seq}.tmp", std::process::id()));
    let _tmp = TempFile(tmp_path.clone());
    smooth_platform::image::save_png(&tmp_path, pixels).map_err(|_| "PNG 编码或写入失败".to_string())?;
    publish_unique(&tmp_path, dir, stamp).map_err(|_| "无法生成唯一保存文件".to_string())
}

fn save_to_pictures_monolith(pixels: &Pixels) -> std::result::Result<PathBuf, String> {
    let dir = pictures_dir().ok_or_else(|| "无法定位用户图片目录".to_string())?.join("Monolith");
    let stamp = smooth_core::date::stamp(util::local_now());
    write_unique_png(&dir, &stamp, pixels)
}

impl App {
    /// Opens the existing `Editor` on the current monitor using the pin's original `CommittedImage`
    /// pixels centered at 1:1. Never re-captures the desktop and keeps the original pin intact.
    pub(super) fn edit_pin(&mut self, h: isize) {
        // Lock, game, display-change, hands-off, active capture, drag, or DnD isolation.
        if !self.desktop().active || self.capture.editing() || win::captured() || self.taking.is_some() {
            return;
        }
        let Some((image, pin_rect)) = self.capture.pins.iter().find(|p| p.window.0 == h).map(|p| (p.image.clone(), p.state.rect)) else {
            return;
        };

        let cur = util::cursor();
        let anchor = if pin_rect.contains(cur) { cur } else { (pin_rect.x + pin_rect.w / 2, pin_rect.y + pin_rect.h / 2) };
        let mid = util::monitor_at(anchor.0, anchor.1);
        let top = self.st.wins.iter().find(|w| w.monitor == mid && !w.minimized);
        if !self.desktop().available(mid)
            || (self.run.screens != 0 && self.screen(mid).is_none())
            || wins::fullscreen(wins::foreground()) == Some(mid)
            || top.is_some_and(|w| wins::fullscreen(w.hwnd) == Some(mid))
        {
            return;
        }
        let Some(monitor) = util::monitors().into_iter().find(|m| m.id == mid) else {
            return;
        };

        let (frame, area) = match compose_canvas(&monitor, image.pixels()) {
            Ok(v) => v,
            Err(CanvasError::Oversized { iw, ih, mw, mh }) => {
                self.say("贴图超出当前屏幕尺寸", &format!("原图 {iw}×{ih} 大于当前屏 {mw}×{mh}，无法 1:1 无损编辑"));
                return;
            }
            Err(CanvasError::MonitorTooLarge) => {
                self.say("无法编辑贴图", "当前屏幕超出编辑器内存上限");
                return;
            }
            Err(CanvasError::OutOfMemory) => {
                self.say("无法编辑贴图", "可用内存不足，请先关闭部分贴图");
                return;
            }
            Err(CanvasError::Invalid) => {
                self.say("无法编辑贴图", "贴图尺寸过小或像素数据无效");
                return;
            }
        };
        let Some(layout) = Layout::new(vec![monitor]) else {
            self.say("无法编辑贴图", "当前屏幕超出编辑器内存上限");
            return;
        };

        self.close(true);
        self.reset_edge(false);
        self.cancel(crate::app::Tick::Tip);
        self.hover = None;
        self.pointer = None;
        let front = wins::foreground();
        let before = if front == h { 0 } else { front };
        for s in &mut self.screens {
            s.capture_hidden(true, self.game);
        }
        self.capture.set_pins_visible(false);
        // Pin windows are WS_EX_NOACTIVATE, so explicitly claim foreground right before showing the editor.
        util::earn_foreground();

        // Pass empty snap_targets so no desktop window bounds are collected or leaked into source labels,
        // and no UIA background thread is spawned.
        if self.capture.open(layout, frame, before, self.gfx.clone(), Vec::new(), &self.link).is_err() {
            for s in &mut self.screens {
                s.capture_hidden(false, self.game);
            }
            self.sync_pins_visible();
            self.say("编辑未启动", "无法打开贴图编辑器或取得焦点");
            return;
        }

        // Pre-select the centered 1:1 image immediately; existing Action::Pin / Action::Copy / Action::Ocr
        // and Cancel paths handle commits and restore the original pin untouched.
        if let Some(ed) = self.capture.editor.as_mut() {
            ed.snap_gen = 0; // Studio content must not allow desktop sampling via Tab or L.
            ed.selection = area;
            ed.glass.take();
            ed.paint();
        }
    }

    /// Saves a pin's original `CommittedImage` losslessly as PNG into `<Pictures>\Monolith` on a
    /// background thread using a unique non-overwriting filename, then reports via `jobs::Msg::PinSaved`.
    pub(super) fn save_pin(&mut self, h: isize) {
        if !self.desktop().active || self.capture.editing() {
            return;
        }
        let Some(image) = self.capture.pins.iter().find(|p| p.window.0 == h).map(|p| p.image.clone()) else {
            return;
        };
        let px = image.pixels();
        let Some(expected) = (px.w as usize).checked_mul(px.h as usize).and_then(|n| n.checked_mul(4)) else {
            self.say("保存贴图失败", "贴图像素数据无效");
            return;
        };
        if px.w == 0 || px.h == 0 || px.bgra.len() != expected || expected > MAX_BYTES {
            self.say("保存贴图失败", "贴图像素数据无效");
            return;
        }
        let Some(permit) = SavePermit::try_acquire() else {
            self.say("保存队列繁忙", "请等待上一张贴图保存完成");
            return;
        };

        let link = self.link.clone();
        if !util::thread("pin-save", move || {
            let _permit = permit;
            let result = save_to_pictures_monolith(image.pixels());
            drop(image);
            link.send(jobs::Msg::PinSaved(result));
        }) {
            self.say("保存贴图失败", "无法启动后台保存任务");
        }
    }

    /// Handles completion of a background `save_pin` task (`app.rs`: `Msg::PinSaved(r) => self.pin_saved(r)`).
    pub(crate) fn pin_saved(&mut self, result: std::result::Result<PathBuf, String>) {
        // Maintain lock / game / active-capture isolation when a background save finishes late.
        if !self.visible || self.game || self.capture.editing() {
            return;
        }
        match result {
            Ok(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
                self.say("贴图已保存", &name);
            }
            Err(err) => {
                self.say("保存贴图失败", &err);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitor(w: i32, h: i32) -> Monitor {
        Monitor { id: 1, name: "main".into(), x: 0, y: 0, w, h, scale: 1.0, primary: true }
    }

    #[test]
    fn compose_canvas_centers_exact_pixels_and_rejects_oversized() {
        let m = sample_monitor(10, 8);
        let src = Pixels { w: 4, h: 2, bgra: (0..8u8).flat_map(|i| [10 + i, 50 + i, 90 + i, 255]).collect() };
        let (frame, area) = compose_canvas(&m, &src).ok().unwrap();
        assert_eq!(area, Area { x: 3, y: 3, w: 4, h: 2 });
        assert!(frame.fits(10, 8));
        assert_eq!(frame.crop(area).unwrap().0, src);
        // Backdrop pixel outside centered image uses studio background, not desktop data.
        assert_eq!(&frame.0.bgra[0..4], &STUDIO_BG);

        // Full-monitor 1:1 image fits without cropping.
        let full = Pixels { w: 10, h: 8, bgra: [42, 84, 126, 255].repeat(80) };
        let (full_frame, full_area) = compose_canvas(&m, &full).ok().unwrap();
        assert_eq!(full_area, Area { x: 0, y: 0, w: 10, h: 8 });
        assert_eq!(full_frame.crop(full_area).unwrap().0, full);

        // Oversized image is explicitly rejected instead of cropped or downscaled.
        let wide = Pixels { w: 11, h: 8, bgra: vec![255; 11 * 8 * 4] };
        assert!(matches!(compose_canvas(&m, &wide), Err(CanvasError::Oversized { iw: 11, ih: 8, mw: 10, mh: 8 })));
        let tall = Pixels { w: 10, h: 9, bgra: vec![255; 10 * 9 * 4] };
        assert!(matches!(compose_canvas(&m, &tall), Err(CanvasError::Oversized { iw: 10, ih: 9, mw: 10, mh: 8 })));

        // Too-small or malformed pixel buffers are rejected.
        let thin = Pixels { w: 1, h: 4, bgra: vec![255; 16] };
        assert!(matches!(compose_canvas(&m, &thin), Err(CanvasError::Invalid)));
        let short = Pixels { w: 4, h: 2, bgra: vec![255; 8] };
        assert!(matches!(compose_canvas(&m, &short), Err(CanvasError::Invalid)));
    }

    #[test]
    fn write_unique_png_preserves_original_pixels_and_never_overwrites() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(util::thread("repin-save-test", move || {
            let dir = std::env::temp_dir().join(format!("monolith-repin-test-{}-{}", std::process::id(), util::now()));
            let p1 = Pixels { w: 3, h: 2, bgra: [10, 20, 30, 255].repeat(6) };
            let p2 = Pixels { w: 3, h: 2, bgra: [200, 150, 100, 255].repeat(6) };
            let f1 = write_unique_png(&dir, "2026-12-29 120000", &p1).unwrap();
            let f2 = write_unique_png(&dir, "2026-12-29 120000", &p2).unwrap();
            assert_eq!(f1.file_name().unwrap(), "Monolith 2026-12-29 120000.png");
            assert_eq!(f2.file_name().unwrap(), "Monolith 2026-12-29 120000-2.png");
            assert_eq!(smooth_platform::image::load(f1.to_str().unwrap(), 0).unwrap(), p1);
            assert_eq!(smooth_platform::image::load(f2.to_str().unwrap(), 0).unwrap(), p2);
            let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
            assert!(leftovers.is_empty());
            let _ = std::fs::remove_dir_all(&dir);
            tx.send(()).unwrap();
        }));
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    }

    #[test]
    fn save_permit_enforces_in_flight_memory_cap() {
        static LOCAL: AtomicUsize = AtomicUsize::new(0);
        let p1 = SavePermit::try_acquire_in(&LOCAL);
        let p2 = SavePermit::try_acquire_in(&LOCAL);
        assert!(p1.is_some() && p2.is_some());
        assert!(SavePermit::try_acquire_in(&LOCAL).is_none());
        drop(p1);
        assert!(SavePermit::try_acquire_in(&LOCAL).is_some());
        drop(p2);
        assert_eq!(LOCAL.load(Ordering::Acquire), 0);
    }
}
