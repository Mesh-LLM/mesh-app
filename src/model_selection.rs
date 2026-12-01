//! Conservative launcher policy, not Mesh discovery or an inference-engine policy.
//! Joining preserves local serving participation.
use crate::settings::Connection;

// Pinned OpenClaw recipes: d08c80a126097113d1b412d67aaa173aa889b4b8,
// extensions/llama-cpp/src/model-catalog.ts. Budgets include 64K context/runtime.
const GIB: u64 = 1024 * 1024 * 1024;
pub const SMALL: &str = "unsloth/Qwen3.5-4B-GGUF@e87f176479d0855a907a41277aca2f8ee7a09523:Q4_K_M";
pub const GEMMA: &str =
    "unsloth/gemma-4-12b-it-GGUF@fc034cfff751157913579611efad8462ac1be606:Q4_K_M";
/// Sparse: ~3B of 35B parameters active per token, so it serves far more
/// tokens per watt (and runs cooler) than a dense 27B on the same Mac.
pub const LARGE: &str =
    "unsloth/Qwen3.6-35B-A3B-GGUF@a483e9e6cbd595906af30beda3187c2663a1118c:UD-Q4_K_M";

/// The same hardware-fit pick on the public and private mesh: on public the
/// engine's own auto mode otherwise stays on standby with nothing loaded.
pub fn local_model(_connection: &Connection) -> Result<Option<String>, String> {
    let total = memory_bytes()?;
    // Small hosts participate without automatically loading a local model.
    if total < 16 * GIB {
        return Ok(None);
    }
    let available = crate::model_hardware::available_memory()?;
    // Only Apple Silicon is positively identified here as unified GPU memory.
    // Other platforms stay on CPU recipes until a usable GPU budget is probed.
    let accelerated = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    choose(total, available, accelerated).map(|model| model.map(str::to_string))
}

/// Whether this machine can serve `model` at all (total memory and GPU),
/// ignoring what is free right now. Used for an explicit choice.
pub fn fits(model: &str) -> bool {
    let Ok(total) = memory_bytes() else {
        return false;
    };
    let accelerated = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    RUNGS
        .iter()
        .find(|(m, ..)| *m == model)
        .is_some_and(|(_, floor, required, gpu)| {
            total >= floor * GIB && total / 4 * 3 >= required * GIB && (!gpu || accelerated)
        })
}

const RUNGS: [(&str, u64, u64, bool); 3] = [
    (LARGE, 128, 26, true),
    (GEMMA, 24, 12, true),
    (SMALL, 16, 6, false),
];

fn choose(total: u64, available: u64, accelerated: bool) -> Result<Option<&'static str>, String> {
    if total < 16 * GIB {
        return Ok(None);
    }
    let budget = available.min(total.saturating_sub((2 * GIB).max(total / 4)));
    for (model, floor, required, gpu) in RUNGS {
        if total >= floor * GIB && budget >= required * GIB && (!gpu || accelerated) {
            return Ok(Some(model));
        }
    }
    Ok(None)
}

#[cfg(target_os = "macos")]
fn memory_bytes() -> Result<u64, String> {
    let mut bytes = 0u64;
    let mut length = std::mem::size_of::<u64>();
    // SAFETY: valid NUL-terminated name and correctly sized writable u64 buffer;
    // no new value is supplied, so this is a read-only sysctl.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut bytes as *mut u64).cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || length != std::mem::size_of::<u64>() {
        return Err("Cannot read local memory for private model selection".into());
    }
    Ok(bytes)
}

#[cfg(target_os = "linux")]
fn memory_bytes() -> Result<u64, String> {
    let info = std::fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?;
    info.lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|line| line.split_whitespace().next())
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|kib| kib.checked_mul(1024))
        .ok_or_else(|| "Cannot read local memory for private model selection".into())
}

#[cfg(target_os = "windows")]
fn memory_bytes() -> Result<u64, String> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: MEMORYSTATUSEX is a plain-old-data struct with no invalid bit
    // patterns, so a zeroed value is valid; dwLength must be the struct size
    // before the call, which the next line sets.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: the pointer refers to a live, correctly sized, writable buffer
    // with dwLength initialised as the API requires.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return Err("Cannot read local memory for private model selection".into());
    }
    Ok(status.ullTotalPhys)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn memory_bytes() -> Result<u64, String> {
    Err("Private model selection is not supported on this platform yet".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipes_reserve_context_and_host_headroom() {
        for (size, expected) in [
            (16, SMALL),
            (24, GEMMA),
            (32, GEMMA),
            (64, GEMMA),
            (96, GEMMA),
            (128, LARGE),
        ] {
            assert_eq!(
                choose(size * GIB, size * GIB, true).unwrap(),
                Some(expected)
            );
        }
        assert_eq!(choose(127 * GIB, 127 * GIB, true).unwrap(), Some(GEMMA));
        assert_eq!(choose(128 * GIB, 12 * GIB, true).unwrap(), Some(GEMMA));
        assert_eq!(choose(128 * GIB, 128 * GIB, false).unwrap(), Some(SMALL));
        assert_eq!(choose(32 * GIB, 12 * GIB, true).unwrap(), Some(GEMMA));
        assert_eq!(choose(32 * GIB, 10 * GIB, true).unwrap(), Some(SMALL));
        assert_eq!(choose(32 * GIB, 6 * GIB, true).unwrap(), Some(SMALL));
        assert_eq!(choose(128 * GIB, 5 * GIB, true).unwrap(), None);
        for size in [0, 7, 8, 15] {
            for accelerated in [false, true] {
                assert_eq!(choose(size * GIB, 0, accelerated).unwrap(), None);
                assert_eq!(choose(size * GIB, size * GIB, accelerated).unwrap(), None);
            }
        }
        assert_eq!(choose(16 * GIB, 5 * GIB, true).unwrap(), None);
    }
}
