//! `kubache-report`: receives the game's bug reports (`POST /v1/report`, the format in core's
//! `sunrise-bug-report`) and keeps them in SQLite for `kubache-report list | show | status`.
//!
//! It listens on localhost; a reverse proxy in front (nginx, `deploy/nginx.conf`) holds the TLS
//! for `report.kubache.invalid` and passes the client's address in `X-Forwarded-For`, which is
//! believed only from a loopback peer. Reports carry no key: the limits per address and per day
//! and the size cap are what stop a flood (`docs/privacy/report-data.md` lists what is kept).

pub mod api;
pub mod limit;
pub mod store;

use std::time::{SystemTime, UNIX_EPOCH};

/// Unix seconds now.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A new report id for `now`: `YYYYMMDD-HHMMSS-xxxxxxxx` (UTC, then 32 random bits), sortable by
/// time and never made from what the client sent.
pub fn new_id(now: i64) -> String {
    let ((y, mo, d), (h, mi, s)) = utc_parts(now);
    format!(
        "{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}-{:08x}",
        rand::random::<u32>()
    )
}

/// `YYYY-MM-DD HH:MM:SS` UTC.
pub fn utc_string(unix: i64) -> String {
    let ((y, mo, d), (h, mi, s)) = utc_parts(unix);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// Unix seconds at the start of `YYYY-MM-DD` UTC, for `list --since/--until`.
pub fn parse_day(day: &str) -> Option<i64> {
    let mut parts = day.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400)
}

fn utc_parts(unix: i64) -> ((i64, u32, u32), (u32, u32, u32)) {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400) as u32;
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    ((y, m, d), (secs / 3600, secs / 60 % 60, secs % 60))
}

/// `s` with what a terminal would act on (controls, escapes, line separators, bidirectional
/// overrides) shown as `\u{..}`, cut to `max` characters with `…`: safe to print.
pub fn printable(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i == max {
            out.push('…');
            break;
        }
        shown(&mut out, c);
    }
    out
}

/// Like [`printable`] for a text of many lines, whole: keeps line breaks and tabs.
pub fn printable_block(s: &str) -> String {
    let mut out = String::new();
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for c in line.trim_end_matches('\r').chars() {
            if c == '\t' {
                out.push(c)
            } else {
                shown(&mut out, c)
            }
        }
    }
    out
}

fn shown(out: &mut String, c: char) {
    if hidden(c) {
        out.extend(c.escape_default());
    } else {
        out.push(c);
    }
}

fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}' | '\u{061c}'
        )
        || ('\u{202a}'..='\u{202e}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_ids() {
        assert_eq!(utc_string(0), "1970-01-01 00:00:00");
        assert_eq!(utc_string(1_797_292_800), "2026-12-15 00:00:00");
        assert_eq!(parse_day("2026-12-15"), Some(1_797_292_800));
        assert_eq!(parse_day("1970-01-01"), Some(0));
        assert_eq!(
            parse_day("2024-02-29").map(utc_string).as_deref(),
            Some("2024-02-29 00:00:00")
        );
        for bad in ["", "2026-13-01", "2026-12", "2026-12-15-1", "x-1-1"] {
            assert_eq!(parse_day(bad), None, "{bad}");
        }
        let id = new_id(1_797_292_800 + 3661);
        assert!(id.starts_with("20261215-010101-"), "{id}");
        assert_eq!(id.len(), 24);
    }

    #[test]
    fn printable_shows_controls() {
        assert_eq!(printable("a\u{1b}[31mb", 10), "a\\u{1b}[31mb");
        assert_eq!(printable("a\u{202e}b\u{2028}", 10), "a\\u{202e}b\\u{2028}");
        assert_eq!(printable("abcdef", 3), "abc…");
        assert_eq!(printable_block("one\r\ntwo\tx\u{7}"), "one\ntwo\tx\\u{7}");
        assert_eq!(printable("Ж ✓", 10), "Ж ✓");
    }
}
