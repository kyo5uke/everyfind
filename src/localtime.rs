//! This machine's time zone, for the dates in a query.
//!
//! Windows keeps one zone for the whole machine rather than one per user, which is what makes
//! this answer right in the service: it parses queries as `LocalSystem`, and "today" still
//! means the day it is for whoever typed it.

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::Time::{
    SystemTimeToTzSpecificLocalTimeEx, TzSpecificLocalTimeToSystemTimeEx,
};

use crate::index::date::{Civil, Clock};

/// Now, and how to get between UTC and local time.
pub fn clock() -> Clock {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    Clock {
        now,
        to_local,
        to_utc,
    }
}

// The `Ex` forms, which know that a zone's rules were different in other years. The plain ones
// apply this year's daylight saving dates to every year.

fn to_local(secs: i64) -> Option<Civil> {
    let utc = system_time(Civil::from_utc(secs))?;
    let mut local = utc;
    // SAFETY: both point at live SYSTEMTIMEs; a null zone means the current one.
    let ok = unsafe { SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) };
    (ok != 0).then(|| civil(&local))
}

fn to_utc(local: Civil) -> Option<i64> {
    let local = system_time(local)?;
    let mut utc = local;
    // SAFETY: as above.
    let ok = unsafe { TzSpecificLocalTimeToSystemTimeEx(std::ptr::null(), &local, &mut utc) };
    (ok != 0).then(|| civil(&utc).as_utc())
}

/// `None` for a year a `SYSTEMTIME` has no room for.
fn system_time(c: Civil) -> Option<SYSTEMTIME> {
    Some(SYSTEMTIME {
        wYear: c.year.try_into().ok()?,
        wMonth: c.month as u16,
        wDayOfWeek: 0, // ignored on the way in
        wDay: c.day as u16,
        wHour: c.hour as u16,
        wMinute: c.minute as u16,
        wSecond: c.second as u16,
        wMilliseconds: 0,
    })
}

fn civil(t: &SYSTEMTIME) -> Civil {
    Civil {
        year: t.wYear.into(),
        month: t.wMonth.into(),
        day: t.wDay.into(),
        hour: t.wHour.into(),
        minute: t.wMinute.into(),
        second: t.wSecond.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever zone this runs in: noon is an hour no daylight saving rule skips or repeats, so
    /// it survives the round trip, and no zone is more than fourteen hours from UTC.
    #[test]
    fn local_time_goes_there_and_back() {
        for (y, m, d) in [(1999, 7, 1), (2016, 2, 29), (2024, 1, 1), (2026, 7, 1)] {
            let noon = Civil {
                hour: 12,
                ..Civil::day(y, m, d)
            };
            let utc = to_utc(noon).unwrap();
            assert_eq!(to_local(utc), Some(noon));
            assert!((utc - noon.as_utc()).abs() <= 14 * 3_600, "{y}-{m}-{d}");
        }
    }

    #[test]
    fn a_year_windows_cannot_hold_is_refused() {
        assert_eq!(to_utc(Civil::day(70_000, 1, 1)), None);
    }
}
