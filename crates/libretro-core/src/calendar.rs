//! The frontend's calendar clock and time zone.
//!
//! Unlike the monotonic timers of the performance interface, this clock
//! follows the calendar. It need not match the host's: a frontend may offset
//! it or hold it fixed.

use std::ffi::{CStr, c_void};

use crate::{Environment, UnixTime, raw};

/// A point on the frontend's calendar clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CalendarTime {
    /// UTC, without leap seconds. Nanoseconds are 0 on a host with whole
    /// seconds only.
    pub time: UnixTime,
    /// Seconds east of UTC for the emulated local clock, DST included.
    /// Fixed while content is loaded.
    pub utc_offset: i32,
}

impl CalendarTime {
    /// Local time: `time` moved by `utc_offset` and read as UTC.
    pub const fn local(self) -> UnixTime {
        UnixTime::new(
            self.time.seconds().saturating_add(self.utc_offset as i64),
            self.time.subsec_nanos(),
        )
    }

    /// `None` for nanoseconds outside 0 to 999 999 999.
    fn from_raw(time: &raw::retro_calendar_time) -> Option<Self> {
        let nanoseconds = u32::try_from(time.nsec)
            .ok()
            .filter(|nanoseconds| *nanoseconds < 1_000_000_000)?;
        Some(Self {
            time: UnixTime::new(time.sec, nanoseconds),
            utc_offset: time.utc_offset,
        })
    }
}

/// The calendar clock's time zone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CalendarZone {
    /// Seconds east of UTC in standard time, DST excluded. DST is in effect
    /// at a time whose `utc_offset` differs from this.
    pub standard_offset: i32,
    /// The IANA name, such as `Europe/London`. `None` when the frontend
    /// knows only the offset.
    pub name: Option<String>,
}

impl CalendarZone {
    fn from_raw(zone: &raw::retro_calendar_zone) -> Self {
        let name = zone.name.map(|byte| byte as u8);
        Self {
            standard_offset: zone.standard_offset,
            name: CStr::from_bytes_until_nul(&name)
                .ok()
                .filter(|name| !name.is_empty())
                .map(|name| name.to_string_lossy().into_owned()),
        }
    }
}

/// The frontend's calendar clock. Its calls never block, and work on any
/// thread from `load_game` until `unload_game`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CalendarTimeInterface {
    raw: raw::retro_calendar_time_interface,
}

impl CalendarTimeInterface {
    /// The version the frontend provides.
    pub const fn version(self) -> u32 {
        self.raw.interface_version
    }

    /// When the content was loaded, fixed while it stays loaded.
    ///
    /// A core that emulates a clock reads this once, advances it by emulated
    /// time, keeps it running across resets, and keeps the result in its
    /// savestates. After loading a savestate it uses the clock stored there.
    pub fn start_time(self) -> Option<CalendarTime> {
        let get_start_time = self.raw.get_start_time?;
        let mut time = raw::retro_calendar_time::default();
        // SAFETY: The frontend's function, valid until `retro_deinit`, and a
        // time to write.
        if unsafe { get_start_time(&mut time) } {
            CalendarTime::from_raw(&time)
        } else {
            None
        }
    }

    /// The current time on the same clock.
    ///
    /// `None` while the frontend holds the clock fixed, as in netplay or an
    /// input replay: advance the start time by emulated time then. Read it at
    /// load, at reset, when writing save data, or between frames. Reading it
    /// on every clock register access breaks run-ahead.
    pub fn current_time(self) -> Option<CalendarTime> {
        let get_current_time = self.raw.get_current_time?;
        let mut time = raw::retro_calendar_time::default();
        // SAFETY: As in `start_time`.
        if unsafe { get_current_time(&mut time) } {
            CalendarTime::from_raw(&time)
        } else {
            None
        }
    }

    /// The clock's time zone, fixed while the content stays loaded. Keep
    /// what an emulated time zone setting uses in savestates.
    pub fn zone(self) -> Option<CalendarZone> {
        let get_zone = self.raw.get_zone?;
        let mut zone = raw::retro_calendar_zone::default();
        // SAFETY: As in `start_time`.
        unsafe { get_zone(&mut zone) }.then(|| CalendarZone::from_raw(&zone))
    }
}

impl Environment<'_> {
    /// The frontend's calendar clock
    /// (`RETRO_ENVIRONMENT_GET_CALENDAR_TIME_INTERFACE`), from `init` on.
    pub fn calendar_time_interface(&mut self) -> Option<CalendarTimeInterface> {
        let mut interface = raw::retro_calendar_time_interface {
            interface_version: raw::RETRO_CALENDAR_TIME_INTERFACE_VERSION,
            ..Default::default()
        };
        let provided = self.call_env(
            raw::RETRO_ENVIRONMENT_GET_CALENDAR_TIME_INTERFACE,
            (&mut interface as *mut raw::retro_calendar_time_interface).cast::<c_void>(),
        );
        (provided && interface.interface_version != 0)
            .then_some(CalendarTimeInterface { raw: interface })
    }
}

#[cfg(test)]
mod tests {
    use super::{CalendarTime, CalendarZone};
    use crate::{UnixTime, raw};

    #[test]
    fn calendar_time_refuses_bad_nanoseconds_and_reads_local_time() {
        let time = CalendarTime::from_raw(&raw::retro_calendar_time {
            sec: 1_700_000_000,
            nsec: 5,
            utc_offset: -5 * 3600,
        })
        .expect("a valid time");
        assert_eq!(time.time, UnixTime::new(1_700_000_000, 5));
        assert_eq!(time.local(), UnixTime::new(1_700_000_000 - 5 * 3600, 5));

        for nsec in [-1, 1_000_000_000] {
            let time = raw::retro_calendar_time {
                nsec,
                ..Default::default()
            };
            assert_eq!(CalendarTime::from_raw(&time), None);
        }
    }

    #[test]
    fn zone_names_stop_at_nul_and_empty_means_unknown() {
        let mut zone = raw::retro_calendar_zone {
            standard_offset: 3600,
            ..Default::default()
        };
        assert_eq!(CalendarZone::from_raw(&zone).name, None);

        for (slot, byte) in zone.name.iter_mut().zip(b"Europe/Paris\0junk") {
            *slot = *byte as _;
        }
        let parsed = CalendarZone::from_raw(&zone);
        assert_eq!(parsed.standard_offset, 3600);
        assert_eq!(parsed.name.as_deref(), Some("Europe/Paris"));

        // A name without its NUL is not trusted.
        zone.name = [b'x' as _; 64];
        assert_eq!(CalendarZone::from_raw(&zone).name, None);
    }
}
