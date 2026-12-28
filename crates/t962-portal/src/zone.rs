//! Local time. A zone is a name such as `America/New_York`, kept with its rule
//! from the time zone database, such as `EST5EDT,M3.2.0,M11.1.0`.

use alloc::{format, string::String};

const ZONES: &str = include_str!("../zones.txt");
const DAY: i64 = 86_400;

fn rule(name: &str) -> Option<&'static str> {
    ZONES.lines().find_map(|l| {
        let mut words = l.split(' ');
        let rule = words.next()?;
        words.any(|w| w == name).then_some(rule)
    })
}

pub fn known(name: &str) -> bool {
    rule(name).is_some()
}

/// Days since 1970 of a date.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = year - (month <= 2) as i64;
    let year_day = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + year_day - 719_468
}

fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let (era, d) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let y = (d - d / 1460 + d / 36_524 - d / 146_096) / 365;
    let of_year = d - (365 * y + y / 4 - y / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (y + era * 400 + (month <= 2) as i64, month, of_year - (153 * m + 2) / 5 + 1)
}

/// Reads `[-]h[:mm]` from the front, in seconds.
fn hours<'a>(s: &mut &'a str) -> Option<i64> {
    let end = s.find(|c: char| !matches!(c, '-' | '+' | ':' | '0'..='9')).unwrap_or(s.len());
    let (t, rest) = s.split_at(end);
    *s = rest;
    let (h, m) = t.split_once(':').unwrap_or((t, "0"));
    let size = h.trim_start_matches(['-', '+']).parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60;
    Some(if h.starts_with('-') { -size } else { size })
}

fn skip_name(s: &mut &str) {
    let end = match s.strip_prefix('<') {
        Some(r) => r.find('>').map_or(s.len(), |i| i + 2),
        None => s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len()),
    };
    *s = &s[end..];
}

/// When `M<month>.<week>.<day>[/<time>]` comes in a year, on the clocks there.
fn change(s: &str, year: i64) -> Option<i64> {
    let (day, mut time) = s.split_once('/').unwrap_or((s, "2"));
    let mut n = day.strip_prefix('M')?.split('.').map(|n| n.parse::<i64>().ok());
    let (month, week, weekday) = (n.next()??, n.next()??, n.next()??);
    let first = days(year, month, 1);
    let mut d = first + (weekday - (first + 4)).rem_euclid(7) + (week - 1) * 7;
    // Week 5 is the last one.
    let next = days(year + month / 12, month % 12 + 1, 1);
    while d >= next {
        d -= 7
    }
    Some(d * DAY + hours(&mut time)?)
}

/// Seconds to add to UTC.
fn offset(rule: &str, unix: i64) -> Option<i64> {
    let mut s = rule;
    skip_name(&mut s);
    let usual = -hours(&mut s)?;
    if s.is_empty() {
        return Some(usual);
    }
    skip_name(&mut s);
    let summer = if s.starts_with(',') { usual + 3600 } else { -hours(&mut s)? };
    let (from, to) = s.strip_prefix(',')?.split_once(',')?;
    let year = date((unix + usual).div_euclid(DAY)).0;
    let (from, to) = (change(from, year)? - usual, change(to, year)? - summer);
    let on = if from < to { (from..to).contains(&unix) } else { !(to..from).contains(&unix) };
    Some(if on { summer } else { usual })
}

/// Such as `2026-07-04T09:30:00-04:00`. UTC without a known zone.
pub fn local(zone: Option<&str>, unix: u64) -> String {
    let unix = unix as i64;
    let off = zone.and_then(rule).and_then(|r| offset(r, unix)).unwrap_or(0);
    let t = unix + off;
    let ((y, m, d), s) = (date(t.div_euclid(DAY)), t.rem_euclid(DAY));
    let end = match off / 60 {
        0 => "Z".into(),
        m => format!("{}{:02}:{:02}", if m < 0 { '-' } else { '+' }, m.abs() / 60, m.abs() % 60),
    };
    format!("{y}-{m:02}-{d:02}T{:02}:{:02}:{:02}{end}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_match_the_clocks_there() {
        let at = |zone, unix| local(Some(zone), unix);
        assert_eq!(local(None, 0), "1970-01-01T00:00:00Z");
        assert_eq!(local(Some("Mars/Base"), 951_827_696), "2000-02-29T12:34:56Z");
        // An hour either side of the change in New York and in Sydney.
        assert_eq!(at("America/New_York", 1_772_953_199), "2026-03-08T01:59:59-05:00");
        assert_eq!(at("America/New_York", 1_772_953_200), "2026-03-08T03:00:00-04:00");
        assert_eq!(at("America/New_York", 1_793_512_800), "2026-11-01T01:00:00-05:00");
        assert_eq!(at("Australia/Sydney", 1_775_318_399), "2026-04-05T02:59:59+11:00");
        assert_eq!(at("Australia/Sydney", 1_775_318_400), "2026-04-05T02:00:00+10:00");
        assert_eq!(at("Asia/Kolkata", 1_782_864_000), "2026-07-01T05:30:00+05:30");
        assert_eq!(at("America/St_Johns", 1_782_864_000), "2026-06-30T21:30:00-02:30");
    }

    #[test]
    fn every_rule_can_be_read() {
        for l in ZONES.lines() {
            let r = l.split(' ').next().unwrap();
            for month in 0..24 {
                let o = offset(r, 1_767_225_600 + month * 30 * DAY);
                assert!(o.is_some_and(|o| o.abs() <= 14 * 3600), "{r}");
            }
        }
        assert!(known("UTC") && known("Europe/London") && !known("") && !known("EST5"));
    }
}
