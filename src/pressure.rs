//! Is this computer under pressure right now? On a Mac, memory pressure (the
//! same signal Activity Monitor graphs) and thermal pressure, both read from
//! libSystem without spawning tools. On Windows, how much memory is left: it
//! has no reading of heat that works on every PC. `None` means calm, or not
//! knowable here.

/// Whether pressure can be read here at all.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", windows));

/// Why the machine looks busy, for the menu's "Paused: …" line. `sharing`:
/// this computer is serving now, so heavy heat is likely its own doing.
pub fn now(sharing: bool) -> Option<&'static str> {
    imp::memory().or_else(|| imp::thermal(sharing))
}

/// `kern.memorystatus_vm_pressure_level`: 1 normal, 2 warn, 4 critical.
#[cfg(any(target_os = "macos", test))]
fn memory_reason(level: i32) -> Option<&'static str> {
    (level >= 2).then_some("memory pressure")
}

/// `com.apple.system.thermalpressurelevel`: 0 nominal, 1 moderate, 2 heavy,
/// 3 trapping, 4 sleeping. Moderate is normal under sustained load. Serving
/// a model heats the Mac to heavy by itself, so while sharing only trapping
/// (hard throttling) counts; otherwise the share would pause itself on a loop.
#[cfg(any(target_os = "macos", test))]
fn thermal_reason(level: u64, sharing: bool) -> Option<&'static str> {
    let limit = if sharing { 3 } else { 2 };
    (level >= limit).then_some("running hot")
}

/// Little memory left: a 16th of it, between 512 MB and 2 GB. `commit` is what
/// programs can still ask for, page file included. When that runs out, they
/// fail even with memory free.
#[cfg(any(windows, test))]
fn low_memory(total: u64, free: u64, commit: u64) -> Option<&'static str> {
    const MB: u64 = 1024 * 1024;
    let little = (total / 16).clamp(512 * MB, 2048 * MB);
    (free.min(commit) < little).then_some("low on memory")
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_int};

    extern "C" {
        fn notify_register_check(name: *const c_char, token: *mut c_int) -> u32;
        fn notify_get_state(token: c_int, state: *mut u64) -> u32;
    }

    pub fn memory() -> Option<&'static str> {
        let mut level: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        // SAFETY: a NUL-terminated name and an int-sized out buffer.
        let ok = unsafe {
            libc::sysctlbyname(
                c"kern.memorystatus_vm_pressure_level".as_ptr(),
                (&mut level as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        ok.then_some(level).and_then(super::memory_reason)
    }

    pub fn thermal(sharing: bool) -> Option<&'static str> {
        static TOKEN: std::sync::OnceLock<Option<c_int>> = std::sync::OnceLock::new();
        let token = (*TOKEN.get_or_init(|| {
            let mut token = 0;
            // SAFETY: a NUL-terminated name and an int out pointer.
            let status = unsafe {
                notify_register_check(
                    c"com.apple.system.thermalpressurelevel".as_ptr(),
                    &mut token,
                )
            };
            (status == 0).then_some(token)
        }))?;
        let mut level = 0u64;
        // SAFETY: a token from notify_register_check and a u64 out pointer.
        let ok = unsafe { notify_get_state(token, &mut level) } == 0;
        ok.then_some(level)
            .and_then(|level| super::thermal_reason(level, sharing))
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    pub fn memory() -> Option<&'static str> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` carries its own size and outlives the call.
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return None;
        }
        super::low_memory(
            status.ullTotalPhys,
            status.ullAvailPhys,
            status.ullAvailPageFile,
        )
    }

    pub fn thermal(_sharing: bool) -> Option<&'static str> {
        None
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    pub fn memory() -> Option<&'static str> {
        None
    }

    pub fn thermal(_sharing: bool) -> Option<&'static str> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_pressure_counts() {
        assert_eq!(memory_reason(1), None);
        assert_eq!(memory_reason(2), Some("memory pressure"));
        assert_eq!(memory_reason(4), Some("memory pressure"));
        assert_eq!(thermal_reason(0, false), None);
        assert_eq!(
            thermal_reason(1, false),
            None,
            "moderate is normal under load"
        );
        assert_eq!(thermal_reason(2, false), Some("running hot"));
    }

    #[test]
    fn own_serving_heat_does_not_pause_sharing() {
        assert_eq!(thermal_reason(2, true), None, "heavy is our own load");
        assert_eq!(thermal_reason(3, true), Some("running hot"));
    }

    #[test]
    fn little_memory_follows_the_size_of_the_pc() {
        const MB: u64 = 1024 * 1024;
        const GB: u64 = 1024 * MB;
        let low = |total, free, commit| low_memory(total, free, commit).is_some();
        // 4 GB of memory: 512 MB, not 256.
        assert!(low(4 * GB, 500 * MB, 8 * GB));
        assert!(!low(4 * GB, 600 * MB, 8 * GB));
        assert!(low(16 * GB, 1000 * MB, 16 * GB));
        assert!(!low(16 * GB, 1100 * MB, 16 * GB));
        // 128 GB: 2 GB, not 8.
        assert!(!low(128 * GB, 3 * GB, 64 * GB));
        // Memory is free, but programs already asked for all of it.
        assert!(low(16 * GB, 6 * GB, 300 * MB));
    }

    #[test]
    fn reading_this_machine_does_not_crash() {
        let _ = now(false);
        let _ = now(true);
    }
}
