//! Start Mesh when the user signs in. On Windows that is a value under the
//! user's `Run` key, where the startup list in Windows' settings shows it and
//! can switch it off. Not offered elsewhere yet.

/// Told to the app when Windows starts it, so that no window opens.
pub const ARG: &str = "--at-login";

/// Whether this app starts at sign-in; `None` where it cannot be offered.
pub fn enabled() -> Option<bool> {
    imp::enabled()
}

pub fn set(on: bool) -> Result<(), String> {
    imp::set(on)
}

/// Whether a `Run` command line starts `exe`. One left by a copy that has
/// moved does not count, and switching on again repairs it.
#[cfg(any(windows, test))]
fn starts(command: &str, exe: &str) -> bool {
    command
        .trim()
        .strip_prefix('"')
        .and_then(|rest| rest.split_once('"'))
        .is_some_and(|(program, _)| program.eq_ignore_ascii_case(exe))
}

/// Whether Windows' startup list switched the app off. It leaves the command
/// in place and notes its own choice beside it: the first byte is odd for off.
#[cfg(any(windows, test))]
fn switched_off(choice: Option<&[u8]>) -> bool {
    choice
        .and_then(|bytes| bytes.first())
        .is_some_and(|first| first % 2 == 1)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
        RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Windows' startup list keeps what the user switched off.
    const CHOICES: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: &str = "Mesh";

    fn exe() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        exe.into_os_string()
            .into_string()
            .map_err(|_| "Mesh is in a folder Windows cannot start it from.".into())
    }

    pub fn enabled() -> Option<bool> {
        let exe = exe().ok()?;
        let starts = read(RUN).is_some_and(|command| super::starts(&command, &exe));
        let choice = query(CHOICES, RRF_RT_REG_BINARY);
        Some(starts && !super::switched_off(choice.as_deref()))
    }

    pub fn set(on: bool) -> Result<(), String> {
        let command = on.then(|| exe().map(|exe| format!("\"{exe}\" {}", super::ARG)));
        write(RUN, command.transpose()?.as_deref())?;
        if on {
            // Asked for here, after an "off" in Windows' list: the last one
            // counts.
            write(CHOICES, None)?;
        }
        Ok(())
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub(super) fn read(key: &str) -> Option<String> {
        let units: Vec<u16> = query(key, RRF_RT_REG_SZ)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    /// Our value under `key`, as long as it is of this kind.
    fn query(key: &str, kind: u32) -> Option<Vec<u8>> {
        let (key, name) = (wide(key), wide(NAME));
        let mut buffer = vec![0u8; 4096];
        let mut len = buffer.len() as u32;
        // SAFETY: both names are NUL-terminated and `buffer` holds `len` bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                kind,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut len,
            )
        };
        buffer.truncate(len as usize);
        (status == ERROR_SUCCESS).then_some(buffer)
    }

    /// Set the value, or remove it with `None`.
    pub(super) fn write(key: &str, command: Option<&str>) -> Result<(), String> {
        let (key, name) = (wide(key), wide(NAME));
        let status = match command.map(wide) {
            // SAFETY: the names and the value are NUL-terminated, and the size
            // is the value's, in bytes.
            Some(value) => unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                )
            },
            None => {
                // SAFETY: both names are NUL-terminated.
                let status =
                    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
                // Nothing to remove is what was asked for.
                if status == ERROR_FILE_NOT_FOUND {
                    ERROR_SUCCESS
                } else {
                    status
                }
            }
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            let why = std::io::Error::from_raw_os_error(status as i32);
            Err(format!("Windows did not save that: {why}"))
        }
    }

    #[cfg(test)]
    pub(super) fn forget(key: &str) {
        use windows_sys::Win32::System::Registry::RegDeleteKeyW;
        // SAFETY: the name is NUL-terminated.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(key).as_ptr()) };
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn enabled() -> Option<bool> {
        None
    }

    pub fn set(_: bool) -> Result<(), String> {
        Err("Starting with the system is not available here.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_command_that_starts_this_copy_counts() {
        let exe = r"C:\Users\Jane\Mesh\mesh-tray.exe";
        assert!(starts(
            r#""c:\users\jane\mesh\MESH-TRAY.exe" --at-login"#,
            exe
        ));
        assert!(!starts(r#""C:\Old\mesh-tray.exe" --at-login"#, exe));
        assert!(!starts("", exe));
    }

    #[test]
    fn an_app_switched_off_in_the_startup_list_is_off() {
        assert!(!switched_off(None) && !switched_off(Some(&[])));
        assert!(!switched_off(Some(&[2, 0, 0, 0])) && !switched_off(Some(&[6])));
        assert!(switched_off(Some(&[3, 0, 0, 0, 1])));
    }

    /// In a key of its own: the real one belongs to whoever runs the tests.
    #[cfg(windows)]
    #[test]
    fn the_value_is_written_read_and_removed() {
        let key = format!(r"Software\Mesh test {}", std::process::id());
        assert_eq!(imp::read(&key), None);
        assert_eq!(imp::write(&key, None), Ok(()), "nothing to remove");
        imp::write(&key, Some(r#""C:\É\mesh.exe" --at-login"#)).unwrap();
        assert_eq!(
            imp::read(&key).as_deref(),
            Some(r#""C:\É\mesh.exe" --at-login"#)
        );
        imp::write(&key, None).unwrap();
        assert_eq!(imp::read(&key), None);
        imp::forget(&key);
    }
}
