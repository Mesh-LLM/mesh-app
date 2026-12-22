//! Whether somebody is using this PC, and whether it runs on its battery.
//! Read from Windows; elsewhere somebody is always here and it is plugged in.

/// Whether this can be read here at all.
pub const SUPPORTED: bool = cfg!(windows);

/// Without the keyboard or mouse for this long, nobody is here.
pub const AWAY_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Nobody has touched this PC for a while, and nothing fills its screen: a
/// film or a presentation also has somebody in front of it. Windows only tells
/// what our own account does, so another one in use counts as somebody.
pub fn away() -> bool {
    imp::idle() >= AWAY_AFTER && !imp::full_screen() && !imp::other_account()
}

/// Running on the battery right now. Unknown counts as plugged in.
pub fn on_battery() -> bool {
    imp::power().is_some_and(|(line, _)| line == 0)
}

/// Whether there is a battery at all, so a desktop is not asked about it.
pub fn has_battery() -> bool {
    imp::power().is_some_and(|(_, battery)| battery_present(battery))
}

/// `BatteryFlag`: bit 7 says there is none, 255 that Windows does not know.
#[cfg(any(windows, test))]
fn battery_present(flag: u8) -> bool {
    flag & 128 == 0
}

#[cfg(not(any(windows, test)))]
fn battery_present(_: u8) -> bool {
    false
}

/// Both count milliseconds in 32 bits, which start over every 49.7 days.
#[cfg(any(windows, test))]
fn between(last_input: u32, now: u32) -> std::time::Duration {
    std::time::Duration::from_millis(now.wrapping_sub(last_input).into())
}

#[cfg(windows)]
mod imp {
    use std::time::Duration;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTSActive, WTSEnumerateSessionsW, WTSFreeMemory,
        WTS_CURRENT_SERVER_HANDLE,
    };
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN,
    };

    pub fn idle() -> Duration {
        let mut last = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `last` is valid and has its size set.
        if unsafe { GetLastInputInfo(&mut last) } == 0 {
            return Duration::ZERO;
        }
        // SAFETY: no arguments.
        super::between(last.dwTime, unsafe { GetTickCount() })
    }

    pub fn full_screen() -> bool {
        let mut state = 0;
        // SAFETY: `state` is a valid out pointer.
        let ok = unsafe { SHQueryUserNotificationState(&mut state) } == 0;
        ok && [
            QUNS_BUSY,
            QUNS_PRESENTATION_MODE,
            QUNS_RUNNING_D3D_FULL_SCREEN,
        ]
        .contains(&state)
    }

    /// Whether another account is signed in and on a screen, here or remotely.
    /// One that was left by switching to ours is no longer active.
    pub fn other_account() -> bool {
        let mut ours = 0;
        let mut sessions = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: valid out pointers. On success Windows allocates the list,
        // which is freed below.
        let listed = unsafe {
            ProcessIdToSessionId(std::process::id(), &mut ours) != 0
                && WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count)
                    != 0
        };
        if !listed || sessions.is_null() {
            return false;
        }
        // SAFETY: Windows wrote `count` sessions there.
        let other = unsafe { std::slice::from_raw_parts(sessions, count as usize) }
            .iter()
            .any(|session| session.State == WTSActive && session.SessionId != ours);
        // SAFETY: allocated by the call above, and not used after this.
        unsafe { WTSFreeMemory(sessions.cast()) };
        other
    }

    /// `ACLineStatus` (0 is on battery) and `BatteryFlag`.
    pub fn power() -> Option<(u8, u8)> {
        // SAFETY: plain data, valid when all zero.
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: `status` is valid and writable.
        let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
        ok.then_some((status.ACLineStatus, status.BatteryFlag))
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn idle() -> std::time::Duration {
        std::time::Duration::ZERO
    }

    pub fn full_screen() -> bool {
        false
    }

    pub fn other_account() -> bool {
        false
    }

    pub fn power() -> Option<(u8, u8)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn idle_time_survives_the_count_starting_over() {
        assert_eq!(between(1_000, 61_000), Duration::from_secs(60));
        assert_eq!(between(u32::MAX - 999, 1_000), Duration::from_secs(2));
    }

    #[test]
    fn a_desktop_has_no_battery() {
        assert!(!battery_present(128) && !battery_present(255));
        assert!(battery_present(0) && battery_present(8 | 1));
    }

    #[test]
    fn reading_this_machine_does_not_fail() {
        println!(
            "away {}, another account {}, battery {}, on battery {}",
            away(),
            imp::other_account(),
            has_battery(),
            on_battery()
        );
    }
}
