//! English is the source language; the key is the English text itself.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Locale {
    #[default]
    En = 0,
    Zh = 1,
}

static LOCALE: AtomicU8 = AtomicU8::new(Locale::En as u8);

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn set_locale(l: Locale) {
    LOCALE.store(l as u8, Ordering::Relaxed);
}
pub fn locale() -> Locale {
    match LOCALE.load(Ordering::Relaxed) {
        1 => Locale::Zh,
        _ => Locale::En,
    }
}
pub fn chinese() -> bool {
    locale() == Locale::Zh
}

fn table_zh() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    T.get_or_init(|| include_str!("zh.txt").lines().filter_map(|l| l.split_once(" = ")).collect())
}

pub fn tr(en: &'static str) -> &'static str {
    match locale() {
        Locale::En => en,
        Locale::Zh => table_zh().get(en).copied().unwrap_or(en),
    }
}
pub fn known(en: &str) -> bool {
    table_zh().contains_key(en)
}

/// `n` of something, with an English plural and a Chinese counter.
pub fn plural(n: u64, one: &str, many: &str, zh: &str) -> String {
    match locale() {
        Locale::Zh => format!("{n}{zh}"),
        Locale::En => format!("{n} {}", if n == 1 { one } else { many }),
    }
}

pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plurals() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let f = |n| plural(n, "file", "files", "个文件");
        set_locale(Locale::En);
        assert_eq!((f(1), f(2)), ("1 file".into(), "2 files".into()));
        set_locale(Locale::Zh);
        assert_eq!((f(1), f(5)), ("1个文件".into(), "5个文件".into()));
        set_locale(Locale::En);
    }
}
