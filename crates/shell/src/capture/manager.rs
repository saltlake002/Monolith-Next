//! Commands carry a stable id rather than an HWND (which Windows can recycle).
use super::*;
use crate::{
    acts::At,
    state::{Menu, What},
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_TRANSPARENT};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinInfo {
    pub id: u64,
    pub w: u32,
    pub h: u32,
    pub locked: bool,
    pub through: bool,
    pub hidden: bool,
    pub group: u8,
}

impl PinInfo {
    pub(super) fn new(p: &Pixels) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Relaxed), w: p.w, h: p.h, locked: false, through: false, hidden: false, group: 0 }
    }
    pub(super) fn allows(self, e: &Input) -> bool {
        if matches!(e, Input::Cancel | Input::Paint | Input::Interrupted | Input::Lost) {
            return true;
        }
        !self.hidden && !self.through && (!self.locked || matches!(e, Input::Middle(_)))
    }
    pub fn group_name(self) -> char {
        char::from(b'A' + self.group)
    }
}

#[derive(Clone, Copy)]
pub enum Command {
    Manage,
    Group(u8),
    One(u64, Op),
}
#[derive(Clone, Copy)]
pub enum Op {
    Copy,
    Edit,
    Save,
    Lock,
    Through,
    NextGroup,
    Close,
}

impl Pin {
    fn set_through(&mut self, on: bool) -> bool {
        let h = util::hwnd(self.window.0);
        let mask = WS_EX_TRANSPARENT.0 as i32;
        unsafe {
            let style = GetWindowLongW(h, GWL_EXSTYLE);
            SetWindowLongW(h, GWL_EXSTYLE, if on { style | mask } else { style & !mask });
            self.info.through = GetWindowLongW(h, GWL_EXSTYLE) & mask != 0;
        }
        self.info.through == on
    }
    fn end_interaction(&mut self) {
        self.state.end_drag();
        window::release(self.window.0);
    }
}

impl App {
    pub(crate) fn open_pin_menu(&mut self, h: isize) {
        if !self.desktop().active || self.capture.editing() || self.taking.is_some() {
            return;
        }
        let Some(pin) = self.capture.pins.iter_mut().find(|p| p.window.0 == h && !p.info.hidden && !p.info.through) else { return };
        pin.end_interaction();
        let info = pin.info;
        let (x, y) = util::cursor();
        let monitor = util::monitor_at(x, y);
        let Some(screen) = self.screen(monitor).filter(|s| self.desktop().available(s.m.id)).or_else(|| self.screens.iter().find(|s| self.desktop().available(s.m.id))) else { return };
        let m = &screen.m;
        let pos = if monitor == m.id { ((x - m.x) as f32 / screen.scale, (y - m.y) as f32 / screen.scale) } else { (m.w as f32 / screen.scale * 0.5, 40.) };
        let id = m.id;
        screen.raise();
        self.close(false);
        self.open_menu(What::Menu(Menu::Pin(info)), id, pos.0, pos.1);
    }

    pub(crate) fn pin_command(&mut self, cmd: Command, at: At) {
        if !self.desktop().available(at.monitor) || self.capture.editing() {
            return;
        }
        match cmd {
            Command::Manage => {
                if self.capture.pins.is_empty() {
                    self.say(tr("No desktop pins"), tr("Use Ctrl + X after selecting an area"));
                    return;
                }
                let pins = self.capture.pins.iter().map(|p| p.info).collect();
                self.open_menu(What::Menu(Menu::Pins(pins)), at.monitor, at.x, at.y);
            }
            Command::Group(group) => {
                let hide = self.capture.pins.iter().any(|p| p.info.group == group && !p.info.hidden);
                for p in self.capture.pins.iter_mut().filter(|p| p.info.group == group) {
                    p.end_interaction();
                    p.info.hidden = hide;
                }
                self.sync_pins_visible();
            }
            Command::One(id, op) => {
                let Some(i) = self.capture.pins.iter().position(|p| p.info.id == id) else { return };
                let pin = &mut self.capture.pins[i];
                pin.end_interaction();
                let h = pin.window.0;
                match op {
                    Op::Copy => {
                        let image = pin.image.clone();
                        if clipboard::write_image(self.link_host(), image.pixels()) {
                            self.say(tr("Pinned image copied"), "");
                        } else {
                            self.say(tr("Clipboard busy"), "");
                        }
                    }
                    Op::Edit => self.edit_pin(h),
                    Op::Save => self.save_pin(h),
                    Op::Close => {
                        self.capture.pins.remove(i);
                    }
                    Op::Lock => pin.info.locked = !pin.info.locked,
                    Op::Through => {
                        if !pin.set_through(!pin.info.through) {
                            self.say(tr("Could not change click-through"), "");
                        } else if pin.info.through {
                            self.say(tr("Click-through enabled"), tr("Right-click the island to manage pins"));
                        }
                    }
                    Op::NextGroup => {
                        pin.info.group = (pin.info.group + 1) % 3;
                        let group = pin.info.group;
                        let hidden = self.capture.pins.iter().any(|p| p.info.id != id && p.info.group == group && p.info.hidden);
                        self.capture.pins[i].info.hidden = hidden;
                        self.sync_pins_visible();
                        self.pin_command(Command::Manage, at);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locks_gate_motion_and_hidden_pins_do_not_take_input() {
        let p = Pixels { w: 2, h: 2, bgra: vec![255; 16] };
        let mut info = PinInfo::new(&p);
        assert_ne!(info.id, PinInfo::new(&p).id);
        assert!(info.allows(&Input::Down((0, 0))));
        info.locked = true;
        assert!(!info.allows(&Input::Down((0, 0))));
        assert!(!info.allows(&Input::Wheel(120, (1, 1), true)));
        assert!(info.allows(&Input::Middle((0, 0))));
        info.through = true;
        assert!(!info.allows(&Input::Middle((0, 0))));
        info.through = false;
        info.hidden = true;
        assert!(!info.allows(&Input::Middle((0, 0))));
        assert!(info.allows(&Input::Interrupted));
        assert!(info.allows(&Input::Cancel));
    }
    #[test]
    fn native_click_through_can_be_restored_without_changing_other_styles() {
        let r = Area { x: 0, y: 0, w: 4, h: 4 };
        let img = CommittedImage::from_pixels(Pixels { w: 4, h: 4, bgra: vec![255; 64] });
        let mut pin = Pin::new(Window::new(r, true).unwrap(), Arc::new(img), r);
        let h = util::hwnd(pin.window.0);
        let before = unsafe { GetWindowLongW(h, GWL_EXSTYLE) };
        assert!(pin.set_through(true));
        assert_eq!(unsafe { GetWindowLongW(h, GWL_EXSTYLE) }, before | WS_EX_TRANSPARENT.0 as i32);
        assert!(pin.set_through(false));
        assert_eq!(unsafe { GetWindowLongW(h, GWL_EXSTYLE) }, before);
    }
}
