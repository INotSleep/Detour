//! Time as auto-lock needs it: how long the person has been away counts the computer's sleep,
//! which `Instant` does not on macOS and Linux, and the computer going to sleep or its session
//! being locked is the person going away.

use std::time::Duration;

/// Time since the computer started, its sleep included.
pub fn since_boot() -> Duration {
    #[cfg(windows)]
    {
        // SAFETY: no arguments, cannot fail.
        Duration::from_millis(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() })
    }
    #[cfg(target_os = "linux")]
    {
        clock(libc::CLOCK_BOOTTIME)
    }
    // macOS's monotonic clock goes on while it sleeps.
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        clock(libc::CLOCK_MONOTONIC)
    }
}

/// Time the computer was awake since it started: sleep not counted.
pub fn awake() -> Duration {
    #[cfg(windows)]
    {
        let mut t = 0u64;
        // SAFETY: a u64 to write to; the call cannot fail on supported Windows.
        unsafe { windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut t) };
        Duration::from_nanos(t.saturating_mul(100))
    }
    #[cfg(target_os = "linux")]
    {
        clock(libc::CLOCK_MONOTONIC)
    }
    #[cfg(target_os = "macos")]
    {
        clock(libc::CLOCK_UPTIME_RAW)
    }
    // Elsewhere sleep isn't told apart: it is counted as time awake.
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        clock(libc::CLOCK_MONOTONIC)
    }
}

#[cfg(unix)]
fn clock(id: libc::clockid_t) -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a timespec to write to and a clock this system has.
    unsafe { libc::clock_gettime(id, &mut ts) };
    Duration::new(ts.tv_sec.max(0) as u64, ts.tv_nsec.clamp(0, 999_999_999) as u32)
}

/// Whether this user's session is locked (the lock screen is up); None where that isn't known.
pub fn session_locked() -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::RemoteDesktop::{WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx};
        let mut buf: windows_sys::core::PWSTR = std::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: the call allocates the buffer and says its size; it is read only when it is a
        // whole WTSINFOEXW, and freed with WTSFreeMemory.
        unsafe {
            if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buf, &mut len) == 0 || buf.is_null() {
                return None;
            }
            let state = if len as usize >= std::mem::size_of::<WTSINFOEXW>() {
                let info = &*(buf as *const WTSINFOEXW);
                (info.Level == 1).then_some(info.Data.WTSInfoExLevel1.SessionFlags)
            } else {
                None
            };
            WTSFreeMemory(buf.cast());
            match state {
                Some(f) if f == WTS_SESSIONSTATE_LOCK as i32 => Some(true),
                Some(f) if f == WTS_SESSIONSTATE_UNLOCK as i32 => Some(false),
                _ => None,
            }
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Notices the computer sleeping: between two looks, more time passed than it was awake.
pub struct SleepWatch {
    boot: Duration,
    awake: Duration,
}

/// Less than this unaccounted for is the clocks' own drift, not sleep.
const SLEPT: Duration = Duration::from_secs(10);

impl SleepWatch {
    pub fn new() -> Self {
        Self { boot: since_boot(), awake: awake() }
    }

    /// Whether the computer slept since the last look.
    pub fn slept(&mut self) -> bool {
        let (boot, awake) = (since_boot(), awake());
        let asleep = boot.saturating_sub(self.boot).saturating_sub(awake.saturating_sub(self.awake));
        (self.boot, self.awake) = (boot, awake);
        asleep > SLEPT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clocks_move_and_no_sleep_is_seen_without_one() {
        let mut watch = SleepWatch::new();
        let (b, a) = (since_boot(), awake());
        std::thread::sleep(Duration::from_millis(60));
        assert!(since_boot() > b && awake() > a);
        assert!(!watch.slept());
    }
}
