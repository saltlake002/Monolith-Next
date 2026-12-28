//! Timer command and duration parsing: "timer 10", "1h 30m", "半小时" → seconds.

fn zh_digit(c: char) -> Option<i64> {
    match c {
        '零' | '〇' => Some(0),
        '一' => Some(1),
        '二' | '两' | '兩' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

/// Parses an Arabic or Chinese number (0..=99) at the start of `s`, returning `(value, byte_len)`.
fn take_zh_num(s: &str) -> Option<(i64, usize)> {
    let mut end = 0;
    for (idx, c) in s.char_indices() {
        if c.is_ascii_digit() {
            end = idx + c.len_utf8();
        } else {
            break;
        }
    }
    if end > 0 {
        let v = s[..end].parse::<i64>().ok()?;
        return Some((v, end));
    }
    let mut it = s.char_indices().peekable();
    let (_, first) = *it.peek()?;
    if first == '十' {
        let (_, c) = it.next()?;
        let mut len = c.len_utf8();
        let mut v = 10;
        if let Some(&(_, d)) = it.peek() {
            if let Some(u) = zh_digit(d) {
                v += u;
                len += d.len_utf8();
            }
        }
        return Some((v, len));
    }
    let d1 = zh_digit(first)?;
    let (_, c1) = it.next()?;
    let mut len = c1.len_utf8();
    if let Some(&(_, '十')) = it.peek() {
        len += '十'.len_utf8();
        it.next();
        let mut v = d1 * 10;
        if let Some(&(_, d2)) = it.peek() {
            if let Some(u) = zh_digit(d2) {
                v += u;
                len += d2.len_utf8();
            }
        }
        return Some((v, len));
    }
    Some((d1, len))
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

/// Extracts the duration part from a Start search timer command, e.g. `timer 10`, `计时 10分钟`, `倒计时5分钟`.
pub fn timer_query(text: &str) -> Option<&str> {
    let q = text.trim();
    if let Some((head, rest)) = q.split_once(char::is_whitespace) {
        let low = head.to_lowercase();
        if ["timer", "minutnik", "计时", "计时器", "倒计时", "定时", "定时器"].contains(&low.as_str()) {
            let r = rest.trim();
            return (!r.is_empty()).then_some(r);
        }
    }
    for prefix in ["倒计时", "计时器", "定时器", "计时", "定时"] {
        if let Some(rest) = q.strip_prefix(prefix) {
            let r = rest.trim();
            if !r.is_empty() {
                return Some(r);
            }
        }
    }
    None
}

fn zh_duration(text: &str) -> Option<i64> {
    let s: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return None;
    }
    let mut i = 0;
    let mut total = 0i64;
    while i < s.len() {
        let rest = &s[i..];
        if let Some(after) = rest.strip_prefix("半个小时").or_else(|| rest.strip_prefix("半小时")) {
            total = total.checked_add(1800)?;
            i = s.len() - after.len();
            continue;
        }
        if let Some(after) = rest.strip_prefix("一刻钟") {
            total = total.checked_add(900)?;
            i = s.len() - after.len();
            continue;
        }
        // Decimal Arabic number (e.g. `1.5小时`) or integer/Chinese numeral.
        let (val, num_len) = {
            let mut end = 0;
            let mut dots = 0;
            for (idx, c) in rest.char_indices() {
                if c.is_ascii_digit() {
                    end = idx + c.len_utf8();
                } else if c == '.' && end > 0 && dots == 0 {
                    dots += 1;
                    end = idx + 1;
                } else {
                    break;
                }
            }
            if end > 0 && !rest[..end].ends_with('.') {
                (rest[..end].parse::<f64>().ok()?, end)
            } else {
                let (n, l) = take_zh_num(rest)?;
                (n as f64, l)
            }
        };
        let after_n = &rest[num_len..];
        // `1个半小时` / `一个半小时`
        if let Some(after) = after_n.strip_prefix("个半小时") {
            let secs = ((val + 0.5) * 3600.0).round();
            if !(0.0..=DAY_MAX as f64).contains(&secs) {
                return None;
            }
            total = total.checked_add(secs as i64)?;
            i = s.len() - after.len();
            continue;
        }
        let (unit_secs, after_u) =
            if let Some(a) = after_n.strip_prefix("个小时").or_else(|| after_n.strip_prefix("小时")).or_else(|| after_n.strip_prefix("钟头")).or_else(|| after_n.strip_prefix('时')) {
                (3600i64, a)
            } else if let Some(a) = after_n.strip_prefix("分钟").or_else(|| after_n.strip_prefix('分')) {
                (60i64, a)
            } else {
                let a = after_n.strip_prefix("秒钟").or_else(|| after_n.strip_prefix('秒'))?;
                (1i64, a)
            };
        let (extra, next) = if let Some(a) = after_u.strip_prefix('半') {
            if unit_secs >= 60 {
                (unit_secs / 2, a)
            } else {
                return None;
            }
        } else {
            (0, after_u)
        };
        let secs = (val * unit_secs as f64).round();
        if !(0.0..=DAY_MAX as f64).contains(&secs) {
            return None;
        }
        total = total.checked_add(secs as i64)?.checked_add(extra)?;
        i = s.len() - next.len();
    }
    (total > 0 && total <= DAY_MAX).then_some(total)
}

/// `25`, `10m`, `1h 30m`, `90s`, `1:30`, `1小时30分`, `半小时` → seconds.
pub fn duration(text: &str) -> Option<i64> {
    let t = text.trim().replace('：', ":").to_lowercase();
    if let Ok(m) = t.parse::<i64>() {
        return (1..=1440).contains(&m).then(|| m * 60);
    }
    if let Some((m, s)) = t.split_once(':') {
        let v = m.trim().parse::<i64>().ok()?.checked_mul(60)?.checked_add(s.trim().parse().ok()?)?;
        return (v > 0 && v <= DAY_MAX).then_some(v);
    }
    if has_cjk(&t) {
        return zh_duration(&t);
    }
    let (mut total, mut num) = (0i64, String::new());
    let mut unit = String::new();
    let mut flush = |num: &mut String, unit: &mut String| -> Option<()> {
        if num.is_empty() && unit.is_empty() {
            return Some(());
        }
        let k = match unit.as_str() {
            "h" | "hr" | "hour" | "hours" | "godz" | "g" => 3600,
            "m" | "min" | "mins" | "minutes" | "minut" => 60,
            "s" | "sec" | "secs" | "sek" => 1,
            _ => return None,
        };
        let secs = (num.replace(',', ".").parse::<f64>().ok()? * k as f64).round();
        if !(0.0..=DAY_MAX as f64).contains(&secs) {
            return None;
        }
        total = total.checked_add(secs as i64)?;
        num.clear();
        unit.clear();
        Some(())
    };
    for c in t.chars() {
        if c.is_ascii_digit() {
            if !unit.is_empty() {
                flush(&mut num, &mut unit)?;
            }
            num.push(c);
        } else if matches!(c, '.' | ',') && !num.is_empty() && unit.is_empty() {
            // "1.5h", or "2,5 min" the way it is written in Polish.
            num.push(c);
        } else if c.is_alphabetic() {
            unit.push(c);
        }
    }
    flush(&mut num, &mut unit)?;
    (total > 0 && total <= DAY_MAX).then_some(total)
}
const DAY_MAX: i64 = 86_400;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durations() {
        for (s, v) in [
            ("25", 1500),
            ("10m", 600),
            ("1h 30m", 5400),
            ("1h30", 0),
            ("90s", 90),
            ("1:30", 90),
            ("1：30", 90),
            ("5 min", 300),
            ("0", 0),
            ("abc", 0),
            ("99999999999999999999h", 0),
            ("1.5h", 5400),
            ("2,5 min", 150),
            ("0.5 h 10m", 2400),
            ("1..5h", 0),
            ("1.5", 0),
            ("10分钟", 600),
            ("1小时30分", 5400),
            ("半小时", 1800),
            ("1个半小时", 5400),
            ("2分半", 150),
            ("一刻钟", 900),
            ("十分钟", 600),
            ("两小时三十分", 9000),
            ("30秒", 30),
            ("1.5小时", 5400),
            ("随机汉字", 0),
        ] {
            assert_eq!(duration(s).unwrap_or(0), v, "{s}");
        }
        assert_eq!(timer_query("timer 10"), Some("10"));
        assert_eq!(timer_query("计时 10分钟"), Some("10分钟"));
        assert_eq!(timer_query("倒计时5分钟"), Some("5分钟"));
        assert_eq!(timer_query("定时1小时"), Some("1小时"));
        assert_eq!(timer_query("计时"), None);
    }
}
