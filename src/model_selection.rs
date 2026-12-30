//! Conservative launcher policy, not Mesh discovery or an inference-engine policy.
//! Joining preserves local serving participation.
// Pinned OpenClaw recipes: d08c80a126097113d1b412d67aaa173aa889b4b8,
// extensions/llama-cpp/src/model-catalog.ts. Budgets include 64K context/runtime.
const GIB: u64 = 1024 * 1024 * 1024;
/// Below this much memory a machine uses the mesh without sharing a model,
/// whatever its graphics card.
const SMALLEST_HOST: u64 = 16 * GIB;
pub const SMALL: &str = "unsloth/Qwen3.5-4B-GGUF@e87f176479d0855a907a41277aca2f8ee7a09523:Q4_K_M";
pub const GEMMA: &str =
    "unsloth/gemma-4-12b-it-GGUF@fc034cfff751157913579611efad8462ac1be606:Q4_K_M";
/// Sparse MoE (8 of 128 experts per token), so it serves far more tokens
/// per watt (and runs cooler) than a dense model of the same size.
pub const LARGE: &str =
    "unsloth/Inkling-2-Mini-GGUF@8078d149286eec7193795413b9e0643da6d11fa1:UD-Q4_K_XL";

/// The same hardware-fit pick on the public and private mesh: on public the
/// engine's own auto mode otherwise stays on standby with nothing loaded.
/// `limit` is the most memory, in GB, the user lets a model use.
pub fn local_model(limit: Option<u16>) -> Result<Option<String>, String> {
    let total = memory_bytes()?;
    // Small hosts participate without automatically loading a local model.
    if total < SMALLEST_HOST {
        return Ok(None);
    }
    if let Some(model) = on_card(card().min(limit_bytes(limit))) {
        return Ok(Some(model.to_string()));
    }
    let available = crate::model_hardware::available_memory()?.min(limit_bytes(limit));
    // Only Apple Silicon is positively identified here as unified GPU memory.
    // Without a card that holds a bigger recipe, other platforms stay on the
    // one that also runs from the processor.
    let accelerated = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    choose(total, available, accelerated).map(|model| model.map(str::to_string))
}

fn limit_bytes(limit: Option<u16>) -> u64 {
    limit.map_or(u64::MAX, |gb| u64::from(gb) * GIB)
}

/// A limit in the decimal GB the engine's own cap is written in.
pub fn engine_gb(limit: u16) -> f64 {
    limit_bytes(Some(limit)) as f64 / 1e9
}

/// Limits worth offering here: enough for the smallest recipe, and less than
/// the memory models run in, the card's own when it holds a recipe.
pub fn memory_choices() -> Vec<u16> {
    choices_below(match on_card(card()) {
        Some(_) => crate::graphics::total(),
        None => memory_bytes().unwrap_or(0),
    })
}

fn choices_below(total: u64) -> Vec<u16> {
    [8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 256]
        .into_iter()
        .filter(|gb| limit_bytes(Some(*gb)) < total)
        .collect()
}

/// Whether this machine can serve `model` at all (total memory, GPU and the
/// user's limit), ignoring what is free right now. Used for an explicit choice.
pub fn fits(model: &str, limit: Option<u16>) -> bool {
    let Ok(total) = memory_bytes() else {
        return false;
    };
    let accelerated = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    has_room(model, total, card(), limit_bytes(limit), accelerated)
}

fn has_room(model: &str, total: u64, card: u64, limit: u64, accelerated: bool) -> bool {
    if total < SMALLEST_HOST {
        return false;
    }
    let on_card = CARD_RUNGS
        .iter()
        .any(|(m, required)| *m == model && card.min(limit) >= required * GIB);
    on_card
        || RUNGS
            .iter()
            .find(|(m, ..)| *m == model)
            .is_some_and(|(_, floor, required, gpu)| {
                total >= floor * GIB
                    && (total / 4 * 3).min(limit) >= required * GIB
                    && (!gpu || accelerated)
            })
}

const RUNGS: [(&str, u64, u64, bool); 3] = [
    (LARGE, 128, 26, true),
    (GEMMA, 24, 12, true),
    (SMALL, 16, 6, false),
];

/// The free memory, in GB, that a model waits for on a machine without a card
/// that holds one.
pub const FREE_FOR_A_MODEL: u64 = RUNGS[RUNGS.len() - 1].2;

/// Memory of its own a graphics card needs for each recipe: the weights, the
/// engine's tenth on top, and room for context. The largest keeps the budget it
/// has on a Mac, which is more than that. The engine keeps to the card, so the
/// PC's memory does not stretch these.
const CARD_RUNGS: [(&str, u64); 3] = [(LARGE, 26), (GEMMA, 10), (SMALL, 5)];

/// What models can have of this machine's own graphics card, if it has one.
fn card() -> u64 {
    crate::graphics::for_models(crate::graphics::total())
}

/// Whether models run from the processor here although there is a graphics
/// card, which is too small for any of them.
pub fn card_too_small() -> bool {
    on_card(card()).is_none() && crate::graphics::has_its_own()
}

/// The card the engine works on, when there is no doubt: the only one of this
/// PC that can hold a model.
#[cfg(windows)]
pub fn serving_card() -> Option<u64> {
    only_card(&crate::graphics::cards())
}

#[cfg(any(windows, test))]
fn only_card(cards: &[(u64, u64)]) -> Option<u64> {
    let mut able = cards
        .iter()
        .filter(|(_, total)| on_card(crate::graphics::for_models(*total)).is_some());
    let (id, _) = able.next()?;
    able.next().is_none().then_some(*id)
}

fn on_card(memory: u64) -> Option<&'static str> {
    CARD_RUNGS
        .into_iter()
        .find(|(_, required)| memory >= required * GIB)
        .map(|(model, _)| model)
}

fn choose(total: u64, available: u64, accelerated: bool) -> Result<Option<&'static str>, String> {
    if total < SMALLEST_HOST {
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

/// Memory fitted in the machine. The kernel reports it less what the firmware
/// and built-in graphics keep, which puts a 16 GB PC just under 16.
#[cfg(any(target_os = "linux", test))]
fn fitted(reported: u64) -> u64 {
    reported.div_ceil(2 * GIB) * 2 * GIB
}

#[cfg(target_os = "linux")]
fn memory_bytes() -> Result<u64, String> {
    let info = std::fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?;
    info.lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|line| line.split_whitespace().next())
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|kib| kib.checked_mul(1024))
        .map(fitted)
        .ok_or_else(|| "Cannot read local memory for private model selection".into())
}

#[cfg(target_os = "windows")]
fn memory_bytes() -> Result<u64, String> {
    use windows_sys::Win32::System::SystemInformation::{
        GetPhysicallyInstalledSystemMemory, GlobalMemoryStatusEx, MEMORYSTATUSEX,
    };
    // The memory fitted in the PC. What Windows can use is a little less, since
    // built-in graphics keep some, which puts a 16 GB PC just under 16.
    let mut kib = 0u64;
    // SAFETY: the pointer refers to a live, writable u64.
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 && kib > 0 {
        return Ok(kib * 1024);
    }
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
    fn a_memory_limit_steps_down_the_ladder_and_every_offered_one_serves() {
        let pick = |limit| choose(128 * GIB, (128 * GIB).min(limit_bytes(limit)), true).unwrap();
        assert_eq!(pick(None), Some(LARGE));
        assert_eq!(pick(Some(32)), Some(LARGE));
        assert_eq!(pick(Some(24)), Some(GEMMA));
        assert_eq!(pick(Some(12)), Some(GEMMA));
        assert_eq!(pick(Some(8)), Some(SMALL));
        assert_eq!(choices_below(16 * GIB), [8, 12]);
        assert_eq!(choices_below(0), [0u16; 0]);
        for limit in choices_below(512 * GIB) {
            assert!(pick(Some(limit)).is_some(), "{limit} GB serves nothing");
        }
    }

    #[test]
    fn a_card_does_not_make_a_small_pc_a_host() {
        let room = |model, total: u64, card: u64| {
            has_room(model, total * GIB, card * GIB, limit_bytes(None), false)
        };
        // The automatic pick leaves this PC out too, so offering it a model
        // would have the panel wait for one that never loads.
        assert!(!room(SMALL, 12, 8));
        assert!(room(SMALL, 16, 8) && !room(GEMMA, 16, 8));
        assert!(room(GEMMA, 16, 12));
        assert!(!has_room(GEMMA, 16 * GIB, 12 * GIB, 8 * GIB, false));
    }

    #[test]
    fn the_card_the_engine_works_on_is_named_only_without_a_doubt() {
        let (graphics, card, other) = ((1, GIB / 2), (2, 12 * GIB), (3, 8 * GIB));
        assert_eq!(only_card(&[graphics, card]), Some(2));
        assert_eq!(only_card(&[graphics, card, other]), None);
        assert_eq!(only_card(&[graphics]), None);
    }

    #[test]
    fn a_card_is_judged_on_its_own_memory() {
        for (sold, expected) in [
            (4, None),
            (6, Some(SMALL)),
            (8, Some(SMALL)),
            (10, Some(SMALL)),
            (12, Some(GEMMA)),
            (16, Some(GEMMA)),
            (24, Some(GEMMA)),
            (32, Some(LARGE)),
        ] {
            // Windows reports up to a few hundred MB less than what is sold.
            for total in [sold * GIB, sold * GIB - GIB / 4] {
                let left = crate::graphics::for_models(total);
                assert_eq!(on_card(left), expected, "a {sold} GB card");
            }
        }
        assert_eq!(on_card(0), None);
        // Every limit offered beside a card still serves something.
        for limit in choices_below(48 * GIB) {
            assert!(on_card(limit_bytes(Some(limit))).is_some());
        }
    }

    #[test]
    fn a_16_gb_pc_counts_as_16() {
        let gib = |size: f64| (size * GIB as f64) as u64;
        assert_eq!(fitted(gib(15.3)), 16 * GIB);
        assert_eq!(fitted(gib(31.1)), 32 * GIB);
        assert_eq!(fitted(16 * GIB), 16 * GIB);
        // A machine sold with less stays below the floor.
        assert_eq!(fitted(gib(11.6)), 12 * GIB);
        assert_eq!(fitted(gib(7.7)), 8 * GIB);
    }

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
