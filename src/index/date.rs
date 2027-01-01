//! Dates as they are typed into a query: `2024`, `2024-12`, `2024-12-01T09:30`, `today`,
//! `last7days`.
//!
//! Every form names a **span** of time rather than an instant, because that is what the person
//! typing it means: `dm:2024-12` is the whole month, and `dm:>2024-12` is what came after it
//! ended, not after it began. Each one is read into the seconds it starts and ends at, and the
//! comparison picks the end it needs.
//!
//! Dates are typed in local time and the index holds UTC, so something has to know the time
//! zone. That is a Win32 call and this layer makes none, so it arrives as a [`Clock`], which is
//! also what lets the tests pin "now" and the zone.

use super::query::Num;

/// A date and time of day on a wall clock. Which wall is the [`Clock`]'s business.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Civil {
    /// Midnight at the start of a day.
    pub fn day(year: i64, month: u32, day: u32) -> Self {
        Self {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
            second: 0,
        }
    }

    /// Seconds since 1970, reading this wall clock as UTC.
    pub fn as_utc(self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * 86_400
            + i64::from(self.hour) * 3_600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    /// The UTC wall clock at `secs` since 1970.
    pub fn from_utc(secs: i64) -> Self {
        let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
        let s = secs.rem_euclid(86_400) as u32;
        Self {
            year,
            month,
            day,
            hour: s / 3_600,
            minute: s / 60 % 60,
            second: s % 60,
        }
    }

    /// Midnight, `n` days later.
    fn plus_days(self, n: i64) -> Self {
        let (y, m, d) = civil_from_days(days_from_civil(self.year, self.month, self.day) + n);
        Self::day(y, m, d)
    }

    /// The first of the month, `n` months later.
    fn plus_months(self, n: i64) -> Self {
        let months = self.year * 12 + i64::from(self.month) - 1 + n;
        Self::day(months.div_euclid(12), months.rem_euclid(12) as u32 + 1, 1)
    }
}

/// What a date term needs to know about here and now.
#[derive(Clone, Copy)]
pub struct Clock {
    /// Seconds since 1970, UTC.
    pub now: i64,
    /// Seconds since 1970 to the local wall clock. `None` if the zone cannot be asked.
    pub to_local: fn(i64) -> Option<Civil>,
    /// The local wall clock to seconds since 1970.
    pub to_utc: fn(Civil) -> Option<i64>,
}

/// Days from 1970-01-01 to a date in the Gregorian calendar (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A date term's value: `2024`, `>2024-12-01`, `2024-01..2024-03`, `<=yesterday`.
///
/// The result compares against [`FileTimes`](crate::volume::FileTimes) fields. `None` for
/// anything that is not a date, which the caller turns into a literal word, the same as it does
/// for every other malformed value.
pub(super) fn date(v: &str, clock: &Clock) -> Option<Num> {
    let v = v.trim();
    if let Some((a, b)) = v.split_once("..") {
        return Some(within(span(a, clock)?.0, span(b, clock)?.1));
    }
    let (op, v) = [">=", "<=", "==", ">", "<", "="]
        .into_iter()
        .find_map(|op| Some((op, v.strip_prefix(op)?)))
        .unwrap_or(("=", v));
    let (start, end) = span(v, clock)?;
    Some(match op {
        ">=" => Num::Ge(stamp(start)),
        "<=" => Num::Lt(stamp(end)),
        ">" => Num::Ge(stamp(end)),
        "<" => Num::Lt(stamp(start)),
        _ => within(start, end),
    })
}

/// From `start` up to but not including `end`. [`Num::Range`] is closed at both ends.
fn within(start: i64, end: i64) -> Num {
    Num::Range(stamp(start), stamp(end) - 1)
}

/// Into the range the index stores dates in, which is where `FileTimes` clamps them as well:
/// both sides have to agree about what happens to 1950.
fn stamp(secs: i64) -> u64 {
    secs.clamp(1, i64::from(u32::MAX)) as u64
}

/// The `[start, end)` a date names, in seconds since 1970.
fn span(s: &str, clock: &Clock) -> Option<(i64, i64)> {
    let s = s.trim().to_ascii_lowercase();
    if let Some(ago) = s.strip_prefix("last").and_then(duration) {
        // Up to now, the current second included.
        return Some((clock.now.checked_sub(ago)?, clock.now + 1));
    }
    let utc = clock.to_utc;
    let (from, to) = match s.as_str() {
        "today" | "yesterday" | "thismonth" | "lastmonth" | "thisyear" | "lastyear" => {
            let now = (clock.to_local)(clock.now)?;
            let month = Civil::day(now.year, now.month, 1);
            let year = Civil::day(now.year, 1, 1);
            match s.as_str() {
                "today" => (now.plus_days(0), now.plus_days(1)),
                "yesterday" => (now.plus_days(-1), now.plus_days(0)),
                "thismonth" => (month, month.plus_months(1)),
                "lastmonth" => (month.plus_months(-1), month),
                "thisyear" => (year, year.plus_months(12)),
                _ => (year.plus_months(-12), year),
            }
        }
        _ => {
            let (day, time) = match s.split_once('t') {
                Some((d, t)) => (d, Some(t)),
                None => (s.as_str(), None),
            };
            let (date, len) = calendar(day)?;
            match (time, len) {
                // A time of day needs a day to be on.
                (Some(t), Len::Day) => {
                    let (at, secs) = time_of_day(date, t)?;
                    let start = utc(at)?;
                    return Some((start, start + secs));
                }
                (Some(_), _) => return None,
                (None, Len::Year) => (date, date.plus_months(12)),
                (None, Len::Month) => (date, date.plus_months(1)),
                (None, Len::Day) => (date, date.plus_days(1)),
            }
        }
    };
    // Both ends through the zone, rather than one end plus 86,400: the day the clocks change is
    // 23 or 25 hours long.
    Some((utc(from)?, utc(to)?))
}

/// How much of the calendar a date covers.
enum Len {
    Year,
    Month,
    Day,
}

/// `2024`, `2024-12`, `2024-12-01`, the same with `/`, or run together as `202412` and
/// `20241201`. Year first, always: `01/02/2024` is two different days depending on who reads it.
fn calendar(s: &str) -> Option<(Civil, Len)> {
    let digits = s.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = match s.len() {
        6 if digits => vec![&s[..4], &s[4..]],
        8 if digits => vec![&s[..4], &s[4..6], &s[6..]],
        _ if s.contains('/') => s.split('/').collect(),
        _ => s.split('-').collect(),
    };
    if parts[0].len() != 4 || parts.len() > 3 {
        return None;
    }
    let year = i64::from(small(parts[0])?);
    // What Windows itself can convert; a `FILETIME` starts here.
    if year < 1601 {
        return None;
    }
    let month = parts.get(1).map_or(Some(1), |p| small(p))?;
    let day = parts.get(2).map_or(Some(1), |p| small(p))?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let first = Civil::day(year, month, 1);
    if first.plus_days(i64::from(day) - 1).month != month {
        return None; // the 30th of February
    }
    let len = match parts.len() {
        1 => Len::Year,
        2 => Len::Month,
        _ => Len::Day,
    };
    Some((Civil { day, ..first }, len))
}

/// `09`, `09:30` or `09:30:15` on `date`, and how many seconds that names.
fn time_of_day(date: Civil, s: &str) -> Option<(Civil, i64)> {
    let parts: Vec<&str> = s.split(':').collect();
    let secs = match parts.len() {
        1 => 3_600,
        2 => 60,
        3 => 1,
        _ => return None,
    };
    let hour = small(parts[0])?;
    let minute = parts.get(1).map_or(Some(0), |p| small(p))?;
    let second = parts.get(2).map_or(Some(0), |p| small(p))?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some((
        Civil {
            hour,
            minute,
            second,
            ..date
        },
        secs,
    ))
}

/// One to four digits and nothing else. `str::parse` would take `+5` as well.
fn small(s: &str) -> Option<u32> {
    if s.len() > 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `7days`, `12hours`, `30min`: the seconds in it.
fn duration(s: &str) -> Option<i64> {
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit())?);
    let secs = match unit {
        "min" | "mins" | "minute" | "minutes" => 60,
        "hour" | "hours" => 3_600,
        "day" | "days" => 86_400,
        "week" | "weeks" => 604_800,
        _ => return None,
    };
    n.parse::<i64>().ok()?.checked_mul(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2024-03-01 00:30 in Tokyo, which is still February 29th in UTC.
    fn tokyo() -> Clock {
        const NINE_HOURS: i64 = 9 * 3_600;
        Clock {
            now: Civil {
                hour: 15,
                minute: 30,
                ..Civil::day(2024, 2, 29)
            }
            .as_utc(),
            to_local: |s| Some(Civil::from_utc(s + NINE_HOURS)),
            to_utc: |c| Some(c.as_utc() - NINE_HOURS),
        }
    }

    /// Seconds since 1970 of a wall-clock time in Tokyo.
    fn at(y: i64, m: u32, d: u32, hour: u32, minute: u32) -> i64 {
        let c = Civil {
            hour,
            minute,
            ..Civil::day(y, m, d)
        };
        (tokyo().to_utc)(c).unwrap()
    }

    fn read(s: &str) -> Option<Num> {
        date(s, &tokyo())
    }

    fn days(from: i64, to: i64) -> Option<Num> {
        Some(Num::Range(from as u64, to as u64 - 1))
    }

    #[test]
    fn the_calendar_goes_there_and_back() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for z in -140_000..60_000 {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z, "{y}-{m}-{d}");
        }
        let c = Civil {
            hour: 23,
            minute: 59,
            second: 58,
            ..Civil::day(1999, 12, 31)
        };
        assert_eq!(Civil::from_utc(c.as_utc()), c);
    }

    #[test]
    fn a_date_is_the_whole_span_it_names() {
        let (jan, feb, next) = (
            at(2024, 1, 1, 0, 0),
            at(2024, 2, 1, 0, 0),
            at(2025, 1, 1, 0, 0),
        );
        assert_eq!(read("2024"), days(jan, next));
        assert_eq!(read("2024-01"), days(jan, feb));
        assert_eq!(read("2023-12"), days(at(2023, 12, 1, 0, 0), jan));
        let leap = days(at(2024, 2, 29, 0, 0), at(2024, 3, 1, 0, 0));
        for spelling in ["2024-02-29", "2024/2/29", "20240229"] {
            assert_eq!(read(spelling), leap, "{spelling}");
        }
        assert_eq!(read("202401"), read("2024-01"));

        let half_past = at(2024, 2, 29, 9, 30);
        assert_eq!(read("2024-02-29T09:30"), days(half_past, half_past + 60));
        assert_eq!(
            read("2024-02-29t09"),
            days(half_past - 1_800, half_past + 1_800)
        );
        assert_eq!(
            read("2024-02-29T09:30:05"),
            days(half_past + 5, half_past + 6)
        );
    }

    /// `>` is after the span and `<` is before it, so `>2024` does not include 2024.
    #[test]
    fn a_comparison_takes_the_end_of_the_span_it_needs() {
        let (from, to) = (at(2024, 1, 1, 0, 0) as u64, at(2025, 1, 1, 0, 0) as u64);
        assert_eq!(read(">2024"), Some(Num::Ge(to)));
        assert_eq!(read(">=2024"), Some(Num::Ge(from)));
        assert_eq!(read("<2024"), Some(Num::Lt(from)));
        assert_eq!(read("<=2024"), Some(Num::Lt(to)));
        assert_eq!(read("=2024"), read("2024"));
        // Both ends included, as they are for numbers.
        assert_eq!(
            read("2023-12..2024-01"),
            days(at(2023, 12, 1, 0, 0), at(2024, 2, 1, 0, 0))
        );
    }

    /// "Today" is the local day. Half past midnight in Tokyo is the day before in UTC.
    #[test]
    fn words_are_read_against_the_local_day() {
        let midnight = at(2024, 3, 1, 0, 0);
        assert_eq!(read("today"), days(midnight, at(2024, 3, 2, 0, 0)));
        assert_eq!(read("Yesterday"), days(at(2024, 2, 29, 0, 0), midnight));
        assert_eq!(read("thismonth"), read("2024-03"));
        assert_eq!(read("lastmonth"), read("2024-02"));
        assert_eq!(read("thisyear"), read("2024"));
        assert_eq!(read("lastyear"), read("2023"));

        let now = tokyo().now;
        assert_eq!(read("last7days"), days(now - 7 * 86_400, now + 1));
        assert_eq!(read("last1hour"), days(now - 3_600, now + 1));
        assert_eq!(read("<last2weeks"), Some(Num::Lt((now - 1_209_600) as u64)));
    }

    /// Dates the index cannot hold are clamped the way the index clamps them, so a comparison
    /// against one still comes out on the right side.
    #[test]
    fn years_outside_what_is_stored_do_not_wrap() {
        assert_eq!(read(">1950"), Some(Num::Ge(1)));
        assert_eq!(read("<1950"), Some(Num::Lt(1)));
        assert_eq!(read("<2300"), Some(Num::Lt(u64::from(u32::MAX))));
        assert_eq!(read("1950"), Some(Num::Range(1, 0)), "matches nothing");
    }

    #[test]
    fn what_is_not_a_date_is_refused() {
        for s in [
            "",
            "2",
            "202",
            "2024-",
            "2024-13",
            "2024-00",
            "2024-02-30",
            "2023-02-29",
            "2024-01-367",
            "2024-1-2-3",
            "01/02/2024",
            "20241301",
            "2024T09",
            "2024-01-01T",
            "2024-01-01T24",
            "2024-01-01T09:60",
            "+024",
            "1600",
            "last",
            "lastdays",
            "last7",
            "last7moons",
            "last99999999999999999999days",
            "last9999999999999999days",
            "2024..",
            "..2024",
            ">",
            "tomorrowish",
            "２０２４",
        ] {
            assert_eq!(read(s), None, "{s:?}");
        }
    }
}
