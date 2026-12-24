use std::time::{SystemTime, UNIX_EPOCH};

use jiff::{Timestamp, tz::TimeZone};

const DAY: u64 = 24 * 60 * 60;

/// UTC, to the second, such as `2026-01-31T09:30:00Z`.
pub fn rfc3339(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (year, month, day) = date(seconds / DAY);
    let (hour, minute, second) = (seconds % DAY / 3600, seconds % 3600 / 60, seconds % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// As people at the site would write it, such as `31 Jan 2026, 20:30`.
pub fn local_minute(time: SystemTime, zone: &TimeZone) -> String {
    local(time, zone, "%-d %b %Y, %H:%M")
}

/// The same without the time of day.
pub fn local_date(time: SystemTime, zone: &TimeZone) -> String {
    local(time, zone, "%-d %b %Y")
}

/// The day at the site, such as `2026-01-31`.
pub fn local_day(time: SystemTime, zone: &TimeZone) -> String {
    local(time, zone, "%Y-%m-%d")
}

fn local(time: SystemTime, zone: &TimeZone, format: &str) -> String {
    // It fails only for times that are thousands of years away.
    let time = Timestamp::try_from(time).unwrap_or_default();
    time.to_zoned(zone.clone()).strftime(format).to_string()
}

/// The date that is this many days after 1970-01-01.
fn date(days: u64) -> (u64, u64, u64) {
    // Counting years from March puts the leap day last, so month lengths follow one pattern. The
    // calendar repeats every 400 years, which is 146,097 days. 719,468 days lie between
    // 0000-03-01 and 1970-01-01.
    let days = days + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn known_times() {
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (1_798_761_599, "2026-12-31T23:59:59Z"),
            (1_798_761_600, "2027-01-01T00:00:00Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(rfc3339(UNIX_EPOCH + Duration::from_secs(seconds)), text);
        }
    }

    #[test]
    fn local_times() {
        let zone = TimeZone::get("Australia/Melbourne").unwrap();
        // One in summer, on the day after the one in UTC, and one in winter.
        for (seconds, minute, day) in [
            (1_769_851_800, "31 Jan 2026, 20:30", "2026-01-31"),
            (1_769_871_600, "1 Feb 2026, 02:00", "2026-02-01"),
            (1_782_864_000, "1 Jul 2026, 10:00", "2026-07-01"),
        ] {
            let time = UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(local_minute(time, &zone), minute);
            assert_eq!(local_day(time, &zone), day);
        }
        assert_eq!(
            local_minute(UNIX_EPOCH, &TimeZone::UTC),
            "1 Jan 1970, 00:00"
        );
    }

    /// Two hundred years, one day at a time, against the lengths of the months.
    #[test]
    fn every_day_follows_the_one_before() {
        let (mut year, mut month, mut day) = (1970, 1, 1);
        for days in 0..73_000 {
            assert_eq!(date(days), (year, month, day));
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let length = match month {
                2 => 28 + u64::from(leap),
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            day += 1;
            if day > length {
                (month, day) = (month + 1, 1);
            }
            if month > 12 {
                (year, month) = (year + 1, 1);
            }
        }
    }
}
