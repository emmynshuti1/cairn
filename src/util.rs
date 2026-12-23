//! Formatting helpers shared by the UI and engines.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Human-readable size using binary units, matching Windows conventions
/// (1 KB = 1024 bytes).
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{:.0} {}", value, UNITS[unit])
    } else if value >= 10.0 {
        format!("{:.1} {}", value, UNITS[unit])
    } else {
        format!("{:.2} {}", value, UNITS[unit])
    }
}

/// Integer with thousands separators: 1234567 -> "1,234,567".
pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{} {many}", format_count(n)) }
}

/// Local calendar time components.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// "Tuesday, 22 December".
pub fn long_date(l: &LocalTime) -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    // Sakamoto's way to the day of the week.
    let (m, d) = (l.month.clamp(1, 12) as usize, l.day as i32);
    let y = l.year as i32 - if m < 3 { 1 } else { 0 };
    let w = (y + y / 4 - y / 100 + y / 400 + [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m - 1] + d).rem_euclid(7);
    format!("{}, {d} {}", DAYS[w as usize], MONTHS[m - 1])
}

pub fn same_day(a: SystemTime, b: SystemTime) -> bool {
    match (to_local(a), to_local(b)) {
        (Some(a), Some(b)) => (a.year, a.month, a.day) == (b.year, b.month, b.day),
        _ => false,
    }
}

/// Converts a `SystemTime` to local time using the system's time-zone rules.
#[cfg(windows)]
pub fn to_local(t: SystemTime) -> Option<LocalTime> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let since = t.duration_since(UNIX_EPOCH).ok()?;
    // FILETIME counts 100-ns intervals since 1601-01-01.
    let ticks = since.as_nanos() / 100 + 116_444_736_000_000_000u128;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(LocalTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
        second: local.wSecond,
    })
}

#[cfg(not(windows))]
pub fn to_local(t: SystemTime) -> Option<LocalTime> {
    let secs = t.duration_since(UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return None;
    }
    Some(LocalTime { year: (tm.tm_year + 1900) as u16, month: (tm.tm_mon + 1) as u16, day: tm.tm_mday as u16, hour: tm.tm_hour as u16, minute: tm.tm_min as u16, second: tm.tm_sec.min(59) as u16 })
}

#[cfg(not(windows))]
pub fn from_local(year: u16, month: u16, day: u16, hour: u16, minute: u16, second: u16) -> Option<SystemTime> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    (tm.tm_year, tm.tm_mon, tm.tm_mday) = (year as i32 - 1900, month as i32 - 1, day as i32);
    (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (hour as i32, minute as i32, second as i32, -1);
    let t = unsafe { libc::mktime(&mut tm) };
    // mktime turns 31 February into 3 March; that isn't a date.
    if t < 0 || tm.tm_mday != day as i32 { None } else { Some(UNIX_EPOCH + Duration::from_secs(t as u64)) }
}

/// Local calendar time → `SystemTime` (inverse of `to_local`).
#[cfg(windows)]
pub fn from_local(year: u16, month: u16, day: u16, hour: u16, minute: u16, second: u16) -> Option<SystemTime> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
    let local = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, wHour: hour, wMinute: minute, wSecond: second, ..Default::default() };
    let mut utc = SYSTEMTIME::default();
    let mut ft = FILETIME::default();
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    let unix_100ns = ticks.checked_sub(116_444_736_000_000_000)?;
    Some(UNIX_EPOCH + Duration::from_nanos(unix_100ns * 100))
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "18 Dec 2026, 14:03" — unambiguous across locales.
pub fn format_datetime(t: Option<SystemTime>) -> String {
    match t.and_then(to_local) {
        Some(l) => format!("{} {} {}, {:02}:{:02}", l.day, MONTHS[(l.month.clamp(1, 12) - 1) as usize], l.year, l.hour, l.minute),
        None => String::new(),
    }
}

pub fn format_date(t: Option<SystemTime>) -> String {
    match t.and_then(to_local) {
        Some(l) => format!("{} {} {}", l.day, MONTHS[(l.month.clamp(1, 12) - 1) as usize], l.year),
        None => String::new(),
    }
}

/// ISO date used in rename templates: 2026-12-18.
pub fn format_iso_date(t: Option<SystemTime>) -> String {
    match t.and_then(to_local) {
        Some(l) => format!("{:04}-{:02}-{:02}", l.year, l.month, l.day),
        None => String::from("0000-00-00"),
    }
}

pub fn format_clock(t: SystemTime) -> String {
    match to_local(t) {
        Some(l) => format!("{:02}:{:02}", l.hour, l.minute),
        None => String::new(),
    }
}

/// "just now", "5 min ago", "3 h ago", "Yesterday", "4 days ago", or a date.
pub fn format_relative(t: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(t).unwrap_or_default().as_secs();
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        86_400..=172_799 => "Yesterday".into(),
        172_800..=604_799 => format!("{} days ago", secs / 86_400),
        _ => format_date(Some(t)),
    }
}

/// "2 h 05 min", "4 min 10 s", "12 s".
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 10 {
        let ms = d.as_millis();
        return if ms < 1000 { format!("{ms} ms") } else { format!("{:.1} s", d.as_secs_f64()) };
    }
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

pub fn format_speed(bytes_per_sec: f64) -> String {
    if bytes_per_sec <= 0.0 || !bytes_per_sec.is_finite() {
        return String::new();
    }
    format!("{}/s", format_size(bytes_per_sec as u64))
}

/// Case-insensitive natural ordering: "file2" < "file10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let mut na = String::new();
                    while let Some(&c) = ai.peek() {
                        if c.is_ascii_digit() { na.push(c); ai.next(); } else { break; }
                    }
                    let mut nb = String::new();
                    while let Some(&c) = bi.peek() {
                        if c.is_ascii_digit() { nb.push(c); bi.next(); } else { break; }
                    }
                    let ta = na.trim_start_matches('0');
                    let tb = nb.trim_start_matches('0');
                    let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                    if ord != Ordering::Equal {
                        return ord;
                    }
                } else {
                    let la = ca.to_lowercase().next().unwrap_or(ca);
                    let lb = cb.to_lowercase().next().unwrap_or(cb);
                    if la != lb {
                        return la.cmp(&lb);
                    }
                    ai.next();
                    bi.next();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_have_their_names() {
        let day = |year, month, day| long_date(&LocalTime { year, month, day, hour: 0, minute: 0, second: 0 });
        assert_eq!(day(2026, 12, 22), "Tuesday, 22 December");
        assert_eq!(day(2024, 2, 29), "Thursday, 29 February");
        assert_eq!(day(2000, 1, 1), "Saturday, 1 January");
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0 bytes");
        assert_eq!(format_size(1), "1 byte");
        assert_eq!(format_size(1023), "1023 bytes");
        assert_eq!(format_size(1024), "1.00 KB");
        assert_eq!(format_size(1536), "1.50 KB");
        assert_eq!(format_size(10 * 1024 * 1024), "10.0 MB");
        assert_eq!(format_size(500 * 1024 * 1024 * 1024), "500 GB");
    }

    #[test]
    fn counts() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1,000");
        assert_eq!(format_count(1234567), "1,234,567");
        assert_eq!(plural(1, "item", "items"), "1 item");
        assert_eq!(plural(2500, "item", "items"), "2,500 items");
    }

    #[test]
    fn natural_order() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("file2", "file10"), Less);
        assert_eq!(natural_cmp("File10", "file9"), Greater);
        assert_eq!(natural_cmp("a", "B"), Less);
        assert_eq!(natural_cmp("img007", "img7"), Less);
        assert_eq!(natural_cmp("abc", "abcd"), Less);
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(12)), "12 s");
        assert_eq!(format_duration(Duration::from_millis(250)), "250 ms");
        assert_eq!(format_duration(Duration::from_millis(2500)), "2.5 s");
        assert_eq!(format_duration(Duration::from_secs(250)), "4 min 10 s");
        assert_eq!(format_duration(Duration::from_secs(7500)), "2 h 05 min");
    }

    #[test]
    fn local_time_roundtrip() {
        let t = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let l = to_local(t).expect("local time");
        assert_eq!(from_local(l.year, l.month, l.day, l.hour, l.minute, l.second), Some(t));
        assert!(l.year == 2023);
        assert!(!format_datetime(Some(t)).is_empty());
    }
}
