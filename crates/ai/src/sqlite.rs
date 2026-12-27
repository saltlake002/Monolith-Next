//! Reading the databases of other programs, with the SQLite that comes with Windows.
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr::{null, null_mut};

#[link(name = "winsqlite3", kind = "raw-dylib")]
extern "system" {
    fn sqlite3_open_v2(path: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
    fn sqlite3_column_text(st: *mut c_void, i: c_int) -> *const u8;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_prepare_v2(db: *mut c_void, sql: *const c_char, len: c_int, st: *mut *mut c_void, tail: *mut *const c_char) -> c_int;
    fn sqlite3_bind_int64(st: *mut c_void, i: c_int, v: i64) -> c_int;
    fn sqlite3_step(st: *mut c_void) -> c_int;
    fn sqlite3_column_count(st: *mut c_void) -> c_int;
    fn sqlite3_column_blob(st: *mut c_void, i: c_int) -> *const c_void;
    fn sqlite3_column_bytes(st: *mut c_void, i: c_int) -> c_int;
    fn sqlite3_finalize(st: *mut c_void) -> c_int;
}
const READONLY: c_int = 1;
const ROW: c_int = 100;
const DONE: c_int = 101;

const URI: c_int = 0x40;
pub struct Db(*mut c_void);

pub struct Row(*mut c_void);
impl Drop for Row {
    fn drop(&mut self) {
        unsafe {
            sqlite3_finalize(self.0);
        }
    }
}
impl Row {
    pub fn text(&self, i: i32) -> Option<String> {
        unsafe {
            if i < 0 || i >= sqlite3_column_count(self.0) {
                return None;
            }
            let p = sqlite3_column_text(self.0, i);
            if p.is_null() {
                return None;
            }
            let len = sqlite3_column_bytes(self.0, i).max(0) as usize;
            Some(String::from_utf8_lossy(std::slice::from_raw_parts(p, len)).into_owned())
        }
    }
}
impl Db {
    pub fn open(path: &Path) -> Option<Self> {
        let path = CString::new(path.to_str()?).ok()?;
        Self::connect(&path, READONLY, 0)
    }
    /// Monitor connections may attach another read-only database by URI.
    pub fn monitor(path: &Path, timeout_ms: i32) -> Option<Self> {
        Self::connect(&sqlite_uri_for_path(path)?, READONLY | URI, timeout_ms)
    }
    fn connect(path: &CStr, flags: i32, timeout_ms: i32) -> Option<Self> {
        let mut db = Self(null_mut());
        unsafe {
            if sqlite3_open_v2(path.as_ptr(), &mut db.0, flags, null()) != 0 || db.0.is_null() {
                return None;
            }
            if sqlite3_busy_timeout(db.0, timeout_ms) != 0 {
                return None;
            }
        }
        Some(db)
    }
    pub fn attach_desktop(&self, path: &Path) -> Option<()> {
        let file = sqlite_uri_for_path(path)?;
        let uri = file.to_str().ok()?.replace('\'', "''");
        self.query(&format!("ATTACH DATABASE '{uri}' AS desktop"), |_| {}).then_some(())
    }
    pub fn query(&self, sql: &str, callback: impl FnMut(&Row)) -> bool {
        let Ok(sql) = CString::new(sql) else { return false };
        self.visit(&sql, None, callback)
    }
    fn visit(&self, sql: &CStr, arg: Option<i64>, mut callback: impl FnMut(&Row)) -> bool {
        let mut st = null_mut();
        unsafe {
            if sqlite3_prepare_v2(self.0, sql.as_ptr(), -1, &mut st, null_mut()) != 0 || st.is_null() {
                return false;
            }
            let row = Row(st);
            if let Some(n) = arg {
                sqlite3_bind_int64(st, 1, n);
            }
            loop {
                match sqlite3_step(st) {
                    ROW => callback(&row),
                    end => return end == DONE,
                }
            }
        }
    }
    pub fn rows(&self, sql: &CStr, arg: i64) -> Option<Vec<Vec<String>>> {
        let mut out = vec![];
        self.visit(sql, Some(arg), |row| unsafe { out.push((0..sqlite3_column_count(row.0)).map(|i| text(row.0, i)).collect()) }).then_some(out)
    }
}
fn sqlite_uri_for_path(path: &Path) -> Option<CString> {
    let raw = path.to_str()?;
    let mut uri = String::from("file:///");
    for ch in raw.chars() {
        match ch {
            '\\' => uri.push('/'),
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3F"),
            '#' => uri.push_str("%23"),
            ' ' => uri.push_str("%20"),
            _ => uri.push(ch),
        }
    }
    uri.push_str("?mode=ro");
    CString::new(uri).ok()
}

impl Drop for Db {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.0) };
    }
}

unsafe fn text(st: *mut c_void, i: c_int) -> String {
    let (p, n) = (sqlite3_column_blob(st, i) as *const u8, sqlite3_column_bytes(st, i));
    if p.is_null() || n <= 0 {
        return String::new();
    }
    String::from_utf8_lossy(std::slice::from_raw_parts(p, n as usize)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values_come_as_text() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        assert_eq!(db.rows(c"SELECT 'zażółć', ?1 + 1, NULL UNION ALL SELECT x'41', 2.5, ''", 41).unwrap(), [["zażółć", "42", ""], ["A", "2.5", ""]]);
        assert!(db.rows(c"SELECT x FROM nothing", 0).is_none());
        assert!(Db::open(Path::new(r"C:\no\such.db")).is_none());
    }
}
