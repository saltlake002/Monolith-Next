pub(super) use monolith_ai::dates::*;
pub(super) fn local_today_days() -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut st);
        days_from_civil(st.wYear as i32, st.wMonth as u32, st.wDay as u32)
    }
}

pub(super) fn month_abbr(m: u32) -> &'static str {
    match m {
        1 => "JAN",
        2 => "FEB",
        3 => "MAR",
        4 => "APR",
        5 => "MAY",
        6 => "JUN",
        7 => "JUL",
        8 => "AUG",
        9 => "SEP",
        10 => "OCT",
        11 => "NOV",
        _ => "DEC",
    }
}

pub(super) fn fmt_reset_short(rem_secs: i64) -> String {
    if rem_secs <= 0 {
        return "NOW".to_string();
    }
    let mins = rem_secs.saturating_add(59) / 60;
    if mins < 60 {
        format!("{}m", mins)
    } else if mins < 60 * 24 {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 {
            format!("{}h", h)
        } else {
            format!("{}h{}m", h, m)
        }
    } else {
        let d = mins / (60 * 24);
        let h = (mins % (60 * 24)) / 60;
        if h == 0 {
            format!("{}d", d)
        } else {
            format!("{}d{}h", d, h)
        }
    }
}
