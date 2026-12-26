// ---------------- Civil Date & ISO-8601 Helpers ----------------

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn parse_fixed_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut val = 0u32;
    for &b in bytes {
        val = val.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(val)
}

pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let m_clamped = m.clamp(1, 12) as i64;
    let d_clamped = d.max(1) as i64;
    let y = (y as i64) - if m_clamped <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m_clamped > 2 { m_clamped - 3 } else { m_clamped + 9 }) + 2) / 5 + d_clamped - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

fn parse_ymd_bytes(b: &[u8]) -> Option<i64> {
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y = parse_fixed_u32(&b[0..4])? as i32;
    let m = parse_fixed_u32(&b[5..7])?;
    let d = parse_fixed_u32(&b[8..10])?;
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let max_d = days_in_month(y, m);
    if d < 1 || d > max_d {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn parse_ymd(s: &str) -> Option<i64> {
    parse_ymd_bytes(s.trim().as_bytes())
}

pub fn parse_iso8601_utc(s: &str) -> Option<i64> {
    parse_utc_instant(s).map(|(seconds, _)| seconds)
}

// Keep fractional precision for ordering competing events within the same second.
pub fn parse_utc_instant(s: &str) -> Option<(i64, u32)> {
    // Accepts RFC 3339 / ISO-8601 UTC or offset timestamps:
    // "2026-12-13T16:54:52.000Z", "2026-12-13T16:54:52+08:00", "2026-12-13 16:54:52"
    let b = s.trim().as_bytes();
    if b.len() < 19 {
        return None;
    }
    if !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let days = parse_ymd_bytes(&b[0..10])?;
    let hh = parse_fixed_u32(&b[11..13])?;
    let mm = parse_fixed_u32(&b[14..16])?;
    let ss = parse_fixed_u32(&b[17..19])?;
    if hh > 23 || mm > 59 || ss > 59 {
        return None;
    }

    let mut idx = 19;
    let mut nanos = 0;
    if b.get(idx) == Some(&b'.') {
        idx += 1;
        let frac_start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            if idx - frac_start < 9 {
                nanos = nanos * 10 + u32::from(b[idx] - b'0');
            }
            idx += 1;
        }
        if idx == frac_start {
            return None;
        }
        nanos *= 10_u32.pow(9usize.saturating_sub(idx - frac_start) as u32);
    }

    let offset_secs: i64 = match &b[idx..] {
        [] | [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] | [sign @ (b'+' | b'-'), h1, h2, m1, m2] => {
            let oh = parse_fixed_u32(&[*h1, *h2])?;
            let om = parse_fixed_u32(&[*m1, *m2])?;
            if oh > 14 || (oh == 14 && om != 0) || om > 59 {
                return None;
            }
            let off = (oh as i64) * 3600 + (om as i64) * 60;
            if *sign == b'+' {
                off
            } else {
                -off
            }
        }
        _ => return None,
    };

    let day_secs = days.checked_mul(86_400)?;
    let time_secs = (hh as i64) * 3600 + (mm as i64) * 60 + (ss as i64);
    Some((day_secs.checked_add(time_secs)?.checked_sub(offset_secs)?, nanos))
}
