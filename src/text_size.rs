//! The size of text chosen in Windows, under Settings > Accessibility.

/// How much larger than usual to write: 1 is the usual size, 2.25 the largest
/// that Windows offers.
pub fn factor() -> f32 {
    from_percent(percent())
}

fn from_percent(percent: Option<u32>) -> f32 {
    percent
        .filter(|percent| (100..=225).contains(percent))
        .map_or(1., |percent| percent as f32 / 100.)
}

/// Nothing until somebody has moved the slider.
#[cfg(windows)]
fn percent() -> Option<u32> {
    use windows_sys::core::w;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut value = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: both names are NUL-terminated and `value` holds `len` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut len,
        )
    };
    (status == 0).then_some(value)
}

#[cfg(not(windows))]
fn percent() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_size_that_windows_offers_changes_the_text() {
        assert_eq!(from_percent(None), 1.);
        assert_eq!(from_percent(Some(100)), 1.);
        assert_eq!(from_percent(Some(150)), 1.5);
        assert_eq!(from_percent(Some(225)), 2.25);
        for odd in [0, 99, 226, u32::MAX] {
            assert_eq!(from_percent(Some(odd)), 1., "{odd}");
        }
    }
}
