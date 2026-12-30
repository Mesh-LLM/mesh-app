//! Memory of the graphics card, which decides what a PC with its own card can
//! serve. A Mac shares one memory between its processor and graphics, so there
//! the machine's memory says it all and this module finds no card.
use std::sync::OnceLock;

/// Memory soldered to the biggest card. Zero without one, and close to zero
/// for graphics built into the processor, which borrow the PC's own memory.
pub fn total() -> u64 {
    static TOTAL: OnceLock<u64> = OnceLock::new();
    *TOTAL.get_or_init(|| {
        cards()
            .into_iter()
            .map(|(_, total)| total)
            .max()
            .unwrap_or(0)
    })
}

/// What models can have of a card with that much memory: the desktop keeps
/// some. Not what is free at the moment, which every open program changes: the
/// model would change with it, and with the model a download of several GB.
pub fn for_models(total: u64) -> u64 {
    total - total / 16
}

/// Every card: the number Windows gives it until it is reinstalled (its LUID)
/// and its own memory.
#[cfg(windows)]
pub fn cards() -> Vec<(u64, u64)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    // SAFETY: DXGI calls that only read, on interfaces this function owns.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return Vec::new();
        };
        (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .filter(|about| about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .map(|about| {
                let luid = about.AdapterLuid;
                (
                    (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart),
                    about.DedicatedVideoMemory as u64,
                )
            })
            .collect()
    }
}

/// Whether this PC has a card that does not share the processor's memory.
/// `DedicatedVideoMemory` does not tell: a processor's own graphics can be
/// given 2 GB in the BIOS, and still use all the rest. False when no card says.
#[cfg(windows)]
pub fn has_its_own() -> bool {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12CreateDevice, ID3D12Device, D3D12_FEATURE_ARCHITECTURE,
        D3D12_FEATURE_DATA_ARCHITECTURE,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    // SAFETY: calls that only read, on interfaces this function owns, and a
    // buffer of the size that goes with it.
    let separate = |adapter: IDXGIAdapter1| unsafe {
        let about = adapter.GetDesc1().ok()?;
        if about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            return None;
        }
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).ok()?;
        let mut memory = D3D12_FEATURE_DATA_ARCHITECTURE::default();
        device?
            .CheckFeatureSupport(
                D3D12_FEATURE_ARCHITECTURE,
                (&raw mut memory).cast(),
                size_of::<D3D12_FEATURE_DATA_ARCHITECTURE>() as u32,
            )
            .ok()?;
        Some(!memory.UMA.as_bool())
    };
    // SAFETY: as above.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return false;
        };
        (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .any(|adapter| separate(adapter) == Some(true))
    }
}

#[cfg(not(windows))]
pub fn has_its_own() -> bool {
    false
}

#[cfg(not(windows))]
fn cards() -> Vec<(u64, u64)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    /// Runs on any machine: with no card it is zero.
    #[test]
    fn a_mac_has_no_card_of_its_own() {
        let total = super::total();
        println!("card: {total} bytes, its own: {}", super::has_its_own());
        assert!(super::for_models(total) <= total);
        assert!(!cfg!(target_os = "macos") || total == 0);
    }
}
