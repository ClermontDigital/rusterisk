//! Seconds since 1970 and dates in UTC, in both directions, for the log and for the end of a
//! certificate. Only for the years 1970 to 9999, which is what a certificate can say.

use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 24 * 60 * 60;
/// From the first of March of the year 0 to the first of January 1970.
const TO_1970: u64 = 719_468;
/// The days of 400 years.
const ERA: u64 = 146_097;

/// A moment in UTC. Not every value of it is a date: [`seconds`] says whether it is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    pub year: u64,
    pub month: u64,
    pub day: u64,
    pub hour: u64,
    pub minute: u64,
    pub second: u64,
}

/// The second that the clock of the system shows. Zero if that clock stands before 1970.
pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

fn days_of(year: u64, month: u64) -> u64 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 31,
    }
}

/// The seconds since 1970 of a date. `None` if there is no such date, or if it is outside the
/// years that are read here. A second 60 is none.
pub fn seconds(date: Date) -> Option<u64> {
    let Date {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = date;
    let real = (1970..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_of(year, month)).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60;
    if !real {
        return None;
    }
    // Years that begin in March, so that the day of a leap year is the last one.
    let (year, month) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = year / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = (era * ERA + day_of_era).checked_sub(TO_1970)?;
    Some(days * DAY + hour * 60 * 60 + minute * 60 + second)
}

/// The date of a second since 1970.
pub fn date(seconds: u64) -> Date {
    let days = seconds / DAY + TO_1970;
    let rest = seconds % DAY;
    let era = days / ERA;
    let day_of_era = days - era * ERA;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let year = year_of_era + era * 400;
    // Back to years that begin in January.
    let (year, month) = if month < 10 {
        (year, month + 3)
    } else {
        (year + 1, month - 9)
    };
    Date {
        year,
        month,
        day,
        hour: rest / (60 * 60),
        minute: rest / 60 % 60,
        second: rest % 60,
    }
}

/// A second since 1970 as the log shows it, such as `2026-12-25T01:02:03Z`.
pub fn stamp(seconds: u64) -> String {
    let Date {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = date(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: u64, month: u64, day: u64, hour: u64, minute: u64, second: u64) -> Date {
        Date {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    #[test]
    fn dates_that_others_have_counted_come_out_the_same() {
        let known = [
            (at(1970, 1, 1, 0, 0, 0), 0),
            (at(1999, 12, 31, 23, 59, 59), 946_684_799),
            (at(2000, 3, 1, 0, 0, 0), 951_868_800),
            (at(2024, 2, 29, 12, 0, 0), 1_709_208_000),
            (at(2026, 12, 25, 1, 2, 3), 1_798_160_523),
            (at(2038, 1, 19, 3, 14, 7), 2_147_483_647),
            (at(2100, 3, 1, 0, 0, 0), 4_107_542_400),
            (at(4096, 1, 1, 0, 0, 0), 67_090_118_400),
            (at(9999, 12, 31, 23, 59, 59), 253_402_300_799),
        ];
        for (day, second) in known {
            assert_eq!(seconds(day), Some(second), "{day:?}");
            assert_eq!(date(second), day, "{second}");
        }
        assert_eq!(stamp(1_798_160_523), "2026-12-25T01:02:03Z");
        assert_eq!(stamp(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn every_day_follows_the_one_before() {
        let mut before = date(0);
        // Until the year 2300, which has three centuries without a leap day and one with it.
        for day in 1..=120_530 {
            let today = date(day * DAY);
            let next = if before.day < days_of(before.year, before.month) {
                at(before.year, before.month, before.day + 1, 0, 0, 0)
            } else if before.month < 12 {
                at(before.year, before.month + 1, 1, 0, 0, 0)
            } else {
                at(before.year + 1, 1, 1, 0, 0, 0)
            };
            assert_eq!(today, next);
            assert_eq!(seconds(today), Some(day * DAY));
            before = today;
        }
        assert_eq!(before, at(2300, 1, 1, 0, 0, 0));
    }

    #[test]
    fn what_is_no_date_has_no_second() {
        for none in [
            at(1969, 12, 31, 23, 59, 59),
            at(10_000, 1, 1, 0, 0, 0),
            at(2026, 0, 1, 0, 0, 0),
            at(2026, 13, 1, 0, 0, 0),
            at(2026, 1, 0, 0, 0, 0),
            at(2026, 4, 31, 0, 0, 0),
            at(2026, 2, 29, 0, 0, 0),
            at(2100, 2, 29, 0, 0, 0),
            at(2026, 1, 1, 24, 0, 0),
            at(2026, 1, 1, 0, 60, 0),
            at(2026, 1, 1, 0, 0, 60),
        ] {
            assert_eq!(seconds(none), None, "{none:?}");
        }
        assert!(seconds(at(2000, 2, 29, 0, 0, 0)).is_some());
        assert!(seconds(at(2024, 2, 29, 0, 0, 0)).is_some());
    }
}
