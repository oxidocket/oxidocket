// SPDX-License-Identifier: MPL-2.0

//! Date and time values: literals (`2026-01-15`, `"2026-01-15 14:30"`, RFC 3339),
//! relative offsets (`-7d`, `+2w`, `-3h`) and functions (`now()`,
//! `startOfWeek(-1w)`, ...). All calendar maths is in UTC and checked, so
//! absurd offsets are errors rather than panics.

use chrono::{
    DateTime, Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Utc,
};

/// A date-only value covers a whole day; an instant is a point in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Day(NaiveDate),
    Instant(DateTime<Utc>),
}

/// Largest offset amount, e.g. `-100000d`.
const MAX_AMOUNT: i64 = 100_000;

/// Units of relative offsets, JQL style: `y` years, `M` months, `w` weeks,
/// `d` days, `h` hours, `m` minutes.
pub const UNITS: &str = "y, M, w, d, h, m";

/// Shift `t` by a relative offset like `-7d`. `Err` explains what is wrong.
pub fn shift(t: DateTime<Utc>, offset: &str) -> Result<DateTime<Utc>, String> {
    let (sign, rest) = match offset.chars().next() {
        Some('-') => (-1i64, &offset[1..]),
        Some('+') => (1, &offset[1..]),
        _ => return Err(format!("relative dates start with + or -, e.g. -{offset}")),
    };
    let unit_at = rest
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("add a unit ({UNITS}), e.g. {offset}d"))?;
    let (digits, unit) = rest.split_at(unit_at);
    let amount: i64 = digits
        .parse()
        .ok()
        .filter(|n| *n <= MAX_AMOUNT)
        .ok_or_else(|| format!("give an amount between 0 and {MAX_AMOUNT}"))?;
    let overflow = || "that date is out of range".to_owned();
    let n = sign * amount;
    let months = |m: i64| -> Result<DateTime<Utc>, String> {
        let abs = u32::try_from(m.unsigned_abs()).map_err(|_| overflow())?;
        if m < 0 {
            t.checked_sub_months(Months::new(abs))
        } else {
            t.checked_add_months(Months::new(abs))
        }
        .ok_or_else(overflow)
    };
    let delta = |d: Option<TimeDelta>| -> Result<DateTime<Utc>, String> {
        d.and_then(|d| t.checked_add_signed(d)).ok_or_else(overflow)
    };
    match unit {
        "y" => months(n * 12),
        "M" => months(n),
        "w" => delta(TimeDelta::try_weeks(n)),
        "d" => delta(TimeDelta::try_days(n)),
        "h" => delta(TimeDelta::try_hours(n)),
        "m" => delta(TimeDelta::try_minutes(n)),
        _ => Err(format!("unknown unit {unit:?}; use one of {UNITS}")),
    }
}

/// Whether a word looks like a relative offset (`-7d`), as opposed to a name.
pub fn is_relative(word: &str) -> bool {
    let mut chars = word.chars();
    matches!(chars.next(), Some('-' | '+')) && chars.next().is_some_and(|c| c.is_ascii_digit())
}

/// Parse a literal date or date-time.
pub fn literal(s: &str) -> Option<When> {
    let s = s.trim();
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(When::Day(d));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(When::Instant(t.with_timezone(&Utc)));
    }
    for fmt in [
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(When::Instant(t.and_utc()));
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
    Year,
}

/// The first instant of the period containing `t` (weeks start on Monday).
pub fn start_of(t: DateTime<Utc>, period: Period) -> Option<DateTime<Utc>> {
    let d = t.date_naive();
    let day = match period {
        Period::Day => d,
        Period::Week => {
            d.checked_sub_days(Days::new(u64::from(d.weekday().num_days_from_monday())))?
        }
        Period::Month => d.with_day(1)?,
        Period::Year => NaiveDate::from_ymd_opt(d.year(), 1, 1)?,
    };
    Some(day.and_time(NaiveTime::MIN).and_utc())
}

/// The last microsecond of the period containing `t`.
pub fn end_of(t: DateTime<Utc>, period: Period) -> Option<DateTime<Utc>> {
    let start = start_of(t, period)?;
    let next = match period {
        Period::Day => start.checked_add_days(Days::new(1))?,
        Period::Week => start.checked_add_days(Days::new(7))?,
        Period::Month => start.checked_add_months(Months::new(1))?,
        Period::Year => start.checked_add_months(Months::new(12))?,
    };
    next.checked_sub_signed(TimeDelta::microseconds(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .expect("ts")
            .with_timezone(&Utc)
    }

    #[test]
    fn shifts_by_relative_offsets() {
        let t = at("2026-03-31T12:00:00Z");
        assert_eq!(shift(t, "-7d").unwrap(), at("2026-03-24T12:00:00Z"));
        assert_eq!(shift(t, "+2w").unwrap(), at("2026-04-14T12:00:00Z"));
        assert_eq!(shift(t, "-1M").unwrap(), at("2026-02-28T12:00:00Z"));
        assert_eq!(shift(t, "-1y").unwrap(), at("2025-03-31T12:00:00Z"));
        assert_eq!(shift(t, "-90m").unwrap(), at("2026-03-31T10:30:00Z"));
        assert!(shift(t, "7d").is_err());
        assert!(shift(t, "-7").is_err());
        assert!(shift(t, "-7x").is_err());
        assert!(shift(t, "-99999999999999999999d").is_err());
        assert!(shift(DateTime::<Utc>::MIN_UTC, "-1d").is_err());
        assert!(shift(t, "-100001d").is_err());
        assert!(
            is_relative("-7d") && is_relative("+1w") && !is_relative("-x") && !is_relative("OXI-1")
        );
    }

    #[test]
    fn parses_literals() {
        assert_eq!(
            literal("2026-01-15"),
            Some(When::Day(NaiveDate::from_ymd_opt(2026, 1, 15).unwrap()))
        );
        assert_eq!(
            literal("2026-01-15 14:30"),
            Some(When::Instant(at("2026-01-15T14:30:00Z")))
        );
        assert_eq!(
            literal("2026-01-15T14:30:00+02:00"),
            Some(When::Instant(at("2026-01-15T12:30:00Z")))
        );
        assert_eq!(literal("2026-13-01"), None);
        assert_eq!(literal("soon"), None);
    }

    #[test]
    fn periods_start_and_end() {
        let t = at("2026-11-26T15:00:00Z"); // a Thursday
        assert_eq!(
            start_of(t, Period::Day).unwrap(),
            at("2026-11-26T00:00:00Z")
        );
        assert_eq!(
            start_of(t, Period::Week).unwrap(),
            at("2026-11-23T00:00:00Z")
        );
        assert_eq!(
            start_of(t, Period::Month).unwrap(),
            at("2026-11-01T00:00:00Z")
        );
        assert_eq!(
            start_of(t, Period::Year).unwrap(),
            at("2026-01-01T00:00:00Z")
        );
        assert_eq!(
            end_of(t, Period::Week).unwrap(),
            at("2026-11-29T23:59:59.999999Z")
        );
        assert_eq!(
            end_of(t, Period::Month).unwrap(),
            at("2026-11-30T23:59:59.999999Z")
        );
    }
}
