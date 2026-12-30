//! Whether what this PC downloads is counted: a phone's hotspot, or a network
//! that Windows was told is metered. Only Windows says so.
use std::time::Duration;

/// Unknown counts as no limit.
pub fn on_this_connection() -> bool {
    let (tell, told) = std::sync::mpsc::channel();
    // A thread of its own: COM keeps its mode for each thread, and a service
    // that hangs must not stop the icon.
    std::thread::spawn(move || {
        let _ = tell.send(imp::cost());
    });
    told.recv_timeout(Duration::from_secs(2))
        .ok()
        .flatten()
        .is_some_and(limited)
}

/// `cost`: what Windows calls NLM_CONNECTION_COST.
fn limited(cost: u32) -> bool {
    const FIXED: u32 = 0x2;
    const VARIABLE: u32 = 0x4;
    const ROAMING: u32 = 0x40000;
    cost & (FIXED | VARIABLE | ROAMING) != 0
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Networking::NetworkListManager::{INetworkCostManager, NetworkListManager};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    pub fn cost() -> Option<u32> {
        // SAFETY: this thread is ours, starts COM first and ends it last, after
        // `manager` is gone; `cost` outlives the call that writes it.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
            let ask = || {
                let manager: INetworkCostManager =
                    CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
                let mut cost = 0;
                manager.GetCost(&mut cost, std::ptr::null()).ok()?;
                Some(cost)
            };
            let cost = ask();
            CoUninitialize();
            cost
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn cost() -> Option<u32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_connection_that_counts_is_limited() {
        for (cost, counted) in [(0, false), (0x1, false), (0x2, true), (0x4, true)] {
            assert_eq!(limited(cost), counted, "{cost:#x}");
        }
        // Without a limit at home, but abroad.
        assert!(limited(0x40001));
        // Windows adds these two to a plan it already counts, or not at all.
        assert!(!limited(0x10001) && limited(0x20002));
    }

    #[test]
    fn a_computer_that_cannot_tell_has_no_limit() {
        // Windows Server has no answer; elsewhere it depends on the network.
        let cost = imp::cost();
        assert_eq!(on_this_connection(), cost.is_some_and(limited));
    }
}
