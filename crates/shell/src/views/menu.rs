//! Right-click menus.
use crate::capture::manager::{Command, Op};
use crate::state::*;
use crate::ui::*;
use smooth_compose::painter::Shared;
use smooth_core::i18n::tr;
use smooth_core::rect;
use smooth_core::stash::StashKind;

struct Item {
    glyph: char,
    label: String,
    act: Act,
    bad: bool,
}
const ROW: f32 = 34.0;
const GAP: f32 = 9.0;

fn items(st: &State, m: &Menu) -> Vec<Option<Item>> {
    let i = |glyph, label: &str, act| Some(Item { glyph, label: label.into(), act, bad: false });
    let bad = |glyph, label: &str, act| Some(Item { glyph, label: label.into(), act, bad: true });
    match m {
        Menu::File(path) => {
            vec![i(g::WINDOW, tr("Open"), Act::Url(path.clone())), i(g::FOLDER, tr("Show in folder"), Act::Reveal(path.clone())), i(g::COPY, tr("Copy the path"), Act::Copy(path.clone()))]
        }
        Menu::Bar => vec![
            i(g::PICTURE, tr("Screenshot"), Act::Capture),
            i(g::PIN, tr("Manage pins"), Act::PinCommand(Command::Manage)),
            i(g::STASH, tr("Clipboard"), Act::Open(What::Clips)),
            i(g::PICKER, tr("Colour picker"), Act::ColorPicker),
            i(g::SEARCH, tr("Search"), Act::Open(What::Start)),
            None,
            i(g::SCREEN, tr("Case display"), Act::Open(What::Settings(Page::Display))),
            i(g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::General))),
            None,
            i(g::CLOSE, tr("Quit"), Act::Quit),
        ],
        Menu::Pin(pin) => {
            let act = |op| Act::PinCommand(Command::One(pin.id, op));
            vec![
                i(g::COPY, tr("Copy"), act(Op::Copy)),
                i(g::EDIT, tr("Draw on it"), act(Op::Edit)),
                i(g::FOLDER, tr("Save PNG"), act(Op::Save)),
                None,
                i(g::PIN, if pin.locked { tr("Unlock position") } else { tr("Freeze position") }, act(Op::Lock)),
                i(g::WINDOW, if pin.through { tr("Restore mouse input") } else { tr("Click-through") }, act(Op::Through)),
                i(g::STASH, &format!("{} {} → {}", tr("Group"), pin.group_name(), char::from(b'A' + (pin.group + 1) % 3)), act(Op::NextGroup)),
                i(g::SCREEN, tr("Manage pins"), Act::PinCommand(Command::Manage)),
                None,
                bad(g::CLOSE, tr("Close pin"), act(Op::Close)),
            ]
        }
        Menu::Pins(pins) => {
            let mut rows = Vec::new();
            for group in 0..3 {
                let mut members = pins.iter().filter(|p| p.group == group).peekable();
                let Some(first) = members.peek() else {
                    continue;
                };
                if !rows.is_empty() {
                    rows.push(None);
                }
                let title = if pins.iter().filter(|p| p.group == group).all(|p| p.hidden) { tr("Show group") } else { tr("Hide group") };
                rows.push(i(g::SCREEN, &format!("{} {}", title, first.group_name()), Act::PinCommand(Command::Group(group))));
                for p in members {
                    let mut label = format!("#{}   {} × {}", p.id, p.w, p.h);
                    if p.hidden {
                        label.push_str(&format!(" · {}", tr("Hidden")));
                    }
                    if p.locked {
                        label.push_str(&format!(" · {}", tr("Lock")));
                    }
                    if p.through {
                        label.push_str(&format!(" · {}", tr("Click-through")));
                    }
                    rows.push(i(g::PICTURE, &label, Act::Open(What::Menu(Menu::Pin(*p)))));
                }
            }
            rows
        }
        Menu::Stash(id) => {
            let Some(x) = st.stash.items.iter().find(|i| i.id == *id) else { return vec![] };
            let mut v = vec![
                i(g::PASTE, tr("Paste"), Act::Paste(*id)),
                i(g::COPY, tr("Copy"), Act::StashCopy(*id)),
                i(if x.pinned { g::UNPIN } else { g::PIN }, if x.pinned { tr("Unpin") } else { tr("Keep") }, Act::StashPin(*id)),
                None,
            ];
            match &x.kind {
                StashKind::Files(f) => {
                    if let Some(f) = f.first() {
                        v.push(i(g::WINDOW, tr("Open"), Act::Url(f.clone())));
                        v.push(i(g::FOLDER, tr("Show in folder"), Act::Reveal(f.clone())));
                    }
                }
                StashKind::Text(_) if x.link().is_some() => v.extend(x.link().map(|l| i(g::GLOBE, tr("Open link"), Act::Url(l.into())))),
                StashKind::Image(p) => {
                    let ocr_label = if x.ocr.is_some() { tr("Copy recognized text") } else { tr("Recognize text") };
                    v.extend([
                        i(g::WINDOW, tr("Pin to desktop"), Act::PinStash(*id)),
                        i(g::TEXT, ocr_label, Act::OcrStash(*id)),
                        i(g::EDIT, tr("Draw on it"), Act::Edit(p.clone())),
                        i(g::FOLDER, tr("Show in folder"), Act::Reveal(p.clone())),
                    ])
                }
                _ => {}
            }
            if v.last().is_some_and(|l| l.is_some()) {
                v.push(None);
            }
            v.push(bad(g::DELETE, tr("Delete"), Act::StashDelete(*id)));
            v
        }
    }
}

pub fn size(st: &State, sh: &Shared, m: &Menu) -> (f32, f32) {
    let v = items(st, m);
    let w = v.iter().flatten().map(|i| sh.measure(&i.label, 13.0, 400, None).0);
    let w = w.fold(120.0, f32::max).min(320.0);
    (w.ceil() + 68.0, v.iter().map(|i| if i.is_some() { ROW } else { GAP }).sum::<f32>() + 14.0)
}

pub fn draw(ui: &mut Ui, m: &Menu) {
    let c = ui.c;
    let mut a = ui.p.area().inset(7.0, 7.0);
    for i in items(ui.st, m) {
        let Some(i) = i else {
            let r = a.cut_top(GAP);
            ui.p.fill(rect(r.x + 8.0, r.cy() - 0.5, r.w - 16.0, 1.0), 0.0, c.line);
            continue;
        };
        let r = a.cut_top(ROW);
        ui.spot(r, &i.label, 11.0, i.act);
        let mut q = r.inset(11.0, 0.0);
        let col = if i.bad { c.bad } else { c.text };
        ui.p.icon(i.glyph, q.cut_left(16.0), 14.0, if i.bad { c.bad } else { c.dim });
        q.cut_left(12.0);
        ui.text(&i.label, q, 13.0, 400, col);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_menu_lists_monolith_direct_actions() {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let st = State::new(Default::default(), look);
        let entries: Vec<Item> = items(&st, &Menu::Bar).into_iter().flatten().collect();
        assert_eq!(entries.len(), 8);
        assert!(matches!(entries[1].act, Act::PinCommand(Command::Manage)));
        assert!(matches!(entries[0].act, Act::Capture));
        assert!(matches!(entries[2].act, Act::Open(What::Clips)));
        assert!(matches!(entries[3].act, Act::ColorPicker));
        assert!(matches!(entries[4].act, Act::Open(What::Start)));
        assert!(matches!(entries[5].act, Act::Open(What::Settings(Page::Display))));
        assert!(matches!(entries[6].act, Act::Open(What::Settings(Page::General))));
        assert!(matches!(entries[7].act, Act::Quit));
    }
}
