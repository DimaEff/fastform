//! Time source for durable decisions and report rendering (`design/47 §1.3`).
//!
//! Every decision and grace period is stored in Unix seconds; RFC 3339 is
//! rendered only for humans. One [`Clock`] is passed into the store so tests
//! are deterministic.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The store's only time source.
pub trait Clock: Send + Sync {
    /// Current time as Unix seconds.
    fn now_unix(&self) -> u64;
    /// Current time as an RFC 3339 UTC string.
    fn now_rfc3339(&self) -> String;
}

/// The wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    #[allow(
        clippy::disallowed_methods,
        reason = "`SystemClock` is the store's single wall-clock source (design/47 §1.3); the geometry ban does not apply"
    )]
    fn now_unix(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs())
    }

    fn now_rfc3339(&self) -> String {
        format_rfc3339(self.now_unix())
    }
}

/// A clock a test can advance.
#[derive(Debug)]
pub struct FixedClock {
    unix: AtomicU64,
}

impl FixedClock {
    /// Creates a clock fixed at `unix` seconds.
    #[must_use]
    pub fn new(unix: u64) -> Self {
        Self {
            unix: AtomicU64::new(unix),
        }
    }

    /// Moves the clock forward by `secs`.
    pub fn advance(&self, secs: u64) {
        self.unix.fetch_add(secs, Ordering::Relaxed);
    }

    /// Sets the clock to `unix` seconds.
    pub fn set(&self, unix: u64) {
        self.unix.store(unix, Ordering::Relaxed);
    }
}

impl Clock for FixedClock {
    fn now_unix(&self) -> u64 {
        self.unix.load(Ordering::Relaxed)
    }

    fn now_rfc3339(&self) -> String {
        format_rfc3339(self.now_unix())
    }
}

/// Renders Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
fn format_rfc3339(unix: u64) -> String {
    let days = i64::try_from(unix / 86_400).unwrap_or(i64::MAX);
    let seconds_of_day = unix % 86_400;
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Converts days since 1970-01-01 to a proleptic Gregorian date.
///
/// This is Howard Hinnant's `civil_from_days`; the crate takes no date
/// dependency, so the conversion is spelled out and unit-tested.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{Clock, FixedClock, SystemClock, format_rfc3339};

    #[test]
    fn epoch_renders_as_utc_midnight() {
        assert_eq!(format_rfc3339(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn known_instants_render_correctly() {
        assert_eq!(format_rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_rfc3339(86_399), "1970-01-01T23:59:59Z");
    }

    #[test]
    fn fixed_clock_advances_and_sets() {
        let clock = FixedClock::new(1_000);
        assert_eq!(clock.now_unix(), 1_000);
        assert_eq!(clock.now_rfc3339(), "1970-01-01T00:16:40Z");
        clock.advance(60);
        assert_eq!(clock.now_unix(), 1_060);
        assert_eq!(clock.now_rfc3339(), "1970-01-01T00:17:40Z");
        clock.set(0);
        assert_eq!(clock.now_rfc3339(), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn clocks_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SystemClock>();
        assert_send_sync::<FixedClock>();
    }
}
