//! Wall-clock time as text: RFC 3339 for `created_at`, RFC 9110 for `date`.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds and nanoseconds since the Unix epoch.
fn now_parts() -> (u64, u32) {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (elapsed.as_secs(), elapsed.subsec_nanos()),
        Err(_) => (0, 0),
    }
}

/// UTC time with a `Z` and only as many fraction digits as needed
/// (`2026-01-01T12:00:00.123Z`), as chrono's `SecondsFormat::AutoSi` writes it.
pub fn now() -> String {
    let (seconds, nanos) = now_parts();
    rfc3339(seconds, nanos)
}

pub fn rfc3339(seconds: u64, nanos: u32) -> String {
    let (year, month, day, hour, minute, second) = civil(seconds);
    let fraction = if nanos == 0 {
        String::new()
    } else if nanos % 1_000_000 == 0 {
        format!(".{:03}", nanos / 1_000_000)
    } else if nanos % 1_000 == 0 {
        format!(".{:06}", nanos / 1_000)
    } else {
        format!(".{nanos:09}")
    };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}Z")
}

/// `Sat, 19 Dec 2026 10:00:00 GMT`, for the `date` header.
pub fn http_date() -> String {
    let (seconds, _) = now_parts();
    let (year, month, day, hour, minute, second) = civil(seconds);
    // 1970-01-01 was a Thursday.
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][((seconds / 86_400) % 7) as usize];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month_name = months[((month as usize) + 11) % 12];
    format!("{weekday}, {day:02} {month_name} {year:04} {hour:02}:{minute:02}:{second:02} GMT")
}

/// Year, month (1-12), day, hour, minute and second of a Unix time, by Howard
/// Hinnant's `civil_from_days`.
fn civil(seconds: u64) -> (u64, u64, u64, u64, u64, u64) {
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    let (hour, minute, second) = (rest / 3_600, (rest % 3_600) / 60, rest % 60);
    // Shift the epoch to 0000-03-01, so leap days come last in each cycle.
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_only_the_fraction_digits_needed() {
        assert_eq!(rfc3339(0, 0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_798_712_400, 123_000_000), "2026-12-31T10:20:00.123Z");
        assert_eq!(rfc3339(1_798_712_400, 123_456_000), "2026-12-31T10:20:00.123456Z");
        assert_eq!(rfc3339(1_798_712_400, 123_456_789), "2026-12-31T10:20:00.123456789Z");
    }

    #[test]
    fn handles_leap_days() {
        // 2028-02-29T00:00:00Z
        assert_eq!(rfc3339(1_835_395_200, 0), "2028-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_835_481_600, 0), "2028-03-01T00:00:00Z");
    }
}
