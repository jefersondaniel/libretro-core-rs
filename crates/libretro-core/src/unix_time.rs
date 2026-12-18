//! Wall-clock times in the form libretro passes them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// A point in time as seconds and nanoseconds since 1970-01-01T00:00:00Z.
///
/// Unlike `SystemTime`, every value the frontend can report fits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnixTime {
    seconds: i64,
    nanoseconds: u32,
}

impl UnixTime {
    pub const EPOCH: Self = Self {
        seconds: 0,
        nanoseconds: 0,
    };

    /// Whole seconds in `nanoseconds` carry into `seconds`.
    pub const fn new(seconds: i64, nanoseconds: u32) -> Self {
        Self {
            seconds: seconds.saturating_add((nanoseconds / NANOS_PER_SECOND) as i64),
            nanoseconds: nanoseconds % NANOS_PER_SECOND,
        }
    }

    pub const fn from_seconds(seconds: i64) -> Self {
        Self {
            seconds,
            nanoseconds: 0,
        }
    }

    /// Whole seconds since the epoch, rounded down.
    pub const fn seconds(self) -> i64 {
        self.seconds
    }

    pub const fn subsec_nanos(self) -> u32 {
        self.nanoseconds
    }

    /// `None` if the platform's `SystemTime` cannot hold this time.
    pub fn to_system_time(self) -> Option<SystemTime> {
        let whole = Duration::from_secs(self.seconds.unsigned_abs());
        let time = if self.seconds >= 0 {
            UNIX_EPOCH.checked_add(whole)?
        } else {
            UNIX_EPOCH.checked_sub(whole)?
        };
        time.checked_add(Duration::from_nanos(u64::from(self.nanoseconds)))
    }

    /// `None` if `time` is more than `i64::MAX` seconds from the epoch.
    pub fn from_system_time(time: SystemTime) -> Option<Self> {
        match time.duration_since(UNIX_EPOCH) {
            Ok(after) => Some(Self {
                seconds: i64::try_from(after.as_secs()).ok()?,
                nanoseconds: after.subsec_nanos(),
            }),
            Err(error) => {
                let before = error.duration();
                let seconds = -i64::try_from(before.as_secs()).ok()?;
                Some(match before.subsec_nanos() {
                    0 => Self::from_seconds(seconds),
                    nanoseconds => Self {
                        seconds: seconds.checked_sub(1)?,
                        nanoseconds: NANOS_PER_SECOND - nanoseconds,
                    },
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_times_normalize_and_round_trip_through_system_time() {
        assert_eq!(
            UnixTime::new(1, 2_500_000_000),
            UnixTime::new(3, 500_000_000)
        );
        assert_eq!(UnixTime::new(-1, 0).seconds(), -1);

        // Multiples of 100 ns, the resolution of Windows' SystemTime.
        for time in [
            UnixTime::EPOCH,
            UnixTime::new(1_700_000_000, 123_400),
            UnixTime::new(-2, 750_000_000),
        ] {
            let system_time = time.to_system_time().expect("time should fit SystemTime");
            assert_eq!(UnixTime::from_system_time(system_time), Some(time));
        }

        let before_epoch = UNIX_EPOCH - Duration::from_millis(1_250);
        assert_eq!(
            UnixTime::from_system_time(before_epoch),
            Some(UnixTime::new(-2, 750_000_000))
        );
        assert!(UnixTime::new(-3, 0) < UnixTime::new(-2, 999_999_999));
    }
}
