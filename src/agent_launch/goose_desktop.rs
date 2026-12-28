//! Goose's desktop application on Windows, opened on this Mesh with a profile
//! of its own. The user's own Goose keeps its settings, keys and sessions, and can
//! be open beside this one.
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, Once, PoisonError};
use std::time::Duration;
use windows_sys::Win32::UI::Shell::{
    AssocQueryStringW, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_EXECUTABLE,
};

const LOOK_AGAIN: Duration = Duration::from_secs(30);

/// Where Goose is, as last seen. The tray asks on every tick, and Goose can be
/// on a drive that no longer answers, so another thread does the looking.
pub fn program() -> Option<PathBuf> {
    static SEEN: Mutex<Option<PathBuf>> = Mutex::new(None);
    static LOOK: Once = Once::new();
    LOOK.call_once(|| {
        std::thread::spawn(|| loop {
            let found = first_goose([registered(), installed()]);
            *SEEN.lock().unwrap_or_else(PoisonError::into_inner) = found;
            std::thread::sleep(LOOK_AGAIN);
        });
    });
    SEEN.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The first of `candidates` that is there and is Goose, not another program
/// that opens `goose://`.
fn first_goose(candidates: impl IntoIterator<Item = Option<PathBuf>>) -> Option<PathBuf> {
    candidates.into_iter().flatten().find(|program| {
        program.is_absolute()
            && program
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Goose.exe"))
            && program.is_file()
    })
}

/// Goose registers `goose://` each time it runs, from whatever folder.
fn registered() -> Option<PathBuf> {
    let scheme: Vec<u16> = "goose".encode_utf16().chain([0]).collect();
    let mut program = vec![0_u16; 32_768];
    let mut length = program.len() as u32;
    // SAFETY: `scheme` ends with a NUL, no verb is given, and `program` is
    // writable and holds `length` UTF-16 code units.
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_EXECUTABLE,
            scheme.as_ptr(),
            std::ptr::null(),
            program.as_mut_ptr(),
            &mut length,
        )
    };
    if result != 0 {
        return None;
    }
    let end = program.iter().position(|unit| *unit == 0)?;
    (end > 0).then(|| OsString::from_wide(&program[..end]).into())
}

/// Before its first run, only its installer's folder is known.
fn installed() -> Option<PathBuf> {
    let programs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs");
    Some(programs.join("Goose").join("Goose.exe"))
}

pub fn open(root: &Path, folder: &Path, port: u16, model: &str) -> Result<(), String> {
    let program = program().ok_or("Install Goose first, then try again.")?;
    let profile = profile(root)?;
    let mut command = command(&program, &profile, folder, port, model);
    let lent = profile.join("visual-cpp");
    if let Err(e) = lend_visual_cpp(&lent) {
        eprintln!("Could not give Goose the Visual C++ files: {e}");
    }
    if lent.is_dir() {
        // Last: Goose hands this `PATH` to the commands it runs.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folders = std::env::split_paths(&path).chain([lent]);
        if let Ok(path) = std::env::join_paths(folders) {
            command.env("PATH", path);
        }
    }
    command
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not open Goose: {e}"))
}

/// Goose's server needs Visual C++, which a PC only has once some program
/// installed it, and Goose's setup doesn't. Mesh's package carries it.
fn lend_visual_cpp(to: &Path) -> std::io::Result<()> {
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default());
    let mesh = std::env::current_exe()?;
    match mesh.parent() {
        Some(mesh) => copy_missing_dlls(mesh, &windows.join("System32"), to),
        None => Ok(()),
    }
}

/// Copies to `to` the DLLs of `mesh` that `windows` lacks. An open Goose would
/// hold Mesh's own ones, and Mesh could not be updated beside it.
fn copy_missing_dlls(mesh: &Path, windows: &Path, to: &Path) -> std::io::Result<()> {
    for file in std::fs::read_dir(mesh)? {
        let file = file?;
        let name = file.file_name();
        let is_dll = Path::new(&name)
            .extension()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("dll"));
        if !is_dll || windows.join(&name).is_file() {
            continue;
        }
        let copy = to.join(&name);
        let length = file.metadata()?.len();
        // The one an open Goose uses cannot be written, and needs not be.
        if !copy.metadata().is_ok_and(|have| have.len() == length) {
            std::fs::create_dir_all(to)?;
            std::fs::copy(file.path(), copy)?;
        }
    }
    Ok(())
}

/// One profile for every launch, so that earlier sessions stay in the list. What
/// the user changed there since is kept.
fn profile(root: &Path) -> Result<PathBuf, String> {
    let profile = root.join("goose");
    let config = profile.join("config").join("config.yaml");
    if !config.exists() {
        std::fs::create_dir_all(profile.join("config")).map_err(|e| e.to_string())?;
        std::fs::write(&config, super::config()).map_err(|e| e.to_string())?;
    }
    Ok(profile)
}

/// Where this Goose keeps its windows. A second one that shares the folder of
/// an open one hands over to it and stops: that one would come forward in the
/// folder and on the port it was opened with, not in what was just chosen. Each
/// open Goose gets its own, and the sessions stay in one list.
fn free_windows_folder(profile: &Path) -> PathBuf {
    let mut folder = profile.join("desktop");
    let mut number = 2;
    while in_use(&folder) {
        folder = profile.join(format!("desktop-{number}"));
        number += 1;
    }
    folder
}

/// Chromium keeps this file open, for itself to write, as long as it runs. One
/// that a power cut left can be opened.
fn in_use(folder: &Path) -> bool {
    let lock = folder.join("lockfile");
    lock.exists() && std::fs::OpenOptions::new().write(true).open(lock).is_err()
}

fn command(program: &Path, profile: &Path, folder: &Path, port: u16, model: &str) -> Command {
    let mut windows = OsString::from("--user-data-dir=");
    windows.push(free_windows_folder(profile));
    let mut command = Command::new(program);
    command
        .arg(windows)
        .arg("--dir")
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("GOOSE_PATH_ROOT", profile)
        // Windows has one place for the keys of every Goose, whatever its folder.
        .env("GOOSE_DISABLE_KEYRING", "1")
        .env("GOOSE_PROVIDER", "openai")
        .env("GOOSE_MODEL", model)
        .env("OPENAI_HOST", format!("http://127.0.0.1:{port}"))
        .env("OPENAI_BASE_PATH", "v1/chat/completions")
        .env("OPENAI_API_KEY", "mesh");
    for name in super::NOT_FOR_AGENTS {
        command.env_remove(name);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn only_an_existing_goose_program_is_opened() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("browser.exe");
        let goose = root.path().join("goose.EXE");
        for program in [&other, &goose] {
            std::fs::write(program, "").unwrap();
        }
        let removed = root.path().join("removed").join("Goose.exe");

        assert_eq!(first_goose([None, None]), None);
        assert_eq!(first_goose([Some("Goose.exe".into())]), None);
        assert_eq!(
            first_goose([Some(other.clone()), Some(removed.clone())]),
            None
        );
        assert_eq!(
            first_goose([Some(other), Some(removed), Some(goose.clone())]),
            Some(goose)
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_goose_that_is_open_keeps_its_windows_folder_to_itself() {
        use std::os::windows::fs::OpenOptionsExt;
        let profile = tempfile::tempdir().unwrap();
        let first = profile.path().join("desktop");
        let second = profile.path().join("desktop-2");
        assert_eq!(free_windows_folder(profile.path()), first);

        std::fs::create_dir(&first).unwrap();
        let lock = first.join("lockfile");
        let open = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            // FILE_SHARE_READ, as Chromium does.
            .share_mode(1)
            .open(&lock)
            .unwrap();
        assert_eq!(free_windows_folder(profile.path()), second);
        drop(open);
        // Left there by a power cut.
        assert!(lock.exists());
        assert_eq!(free_windows_folder(profile.path()), first);
    }

    #[test]
    fn a_profile_keeps_what_the_user_changed_in_it() {
        let root = tempfile::tempdir().unwrap();
        let first = profile(root.path()).unwrap();
        let config = first.join("config").join("config.yaml");
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            super::super::config()
        );

        std::fs::write(&config, "GOOSE_MODE: chat\n").unwrap();
        assert_eq!(profile(root.path()).unwrap(), first);
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            "GOOSE_MODE: chat\n"
        );
    }

    #[test]
    fn goose_gets_only_the_dlls_that_windows_lacks() {
        let root = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            folder
        };
        let (mesh, windows) = (folder("mesh"), folder("windows"));
        let to = root.path().join("goose").join("visual-cpp");
        for name in ["mesh-tray.exe", "msvcp140.dll"] {
            std::fs::write(mesh.join(name), "first").unwrap();
        }
        std::fs::write(windows.join("msvcp140.dll"), "").unwrap();
        copy_missing_dlls(&mesh, &windows, &to).unwrap();
        assert!(!to.exists(), "a PC that has them all gets no folder");

        let lent = to.join("VCRUNTIME140.DLL");
        for content in ["cut", "whole"] {
            std::fs::write(mesh.join("VCRUNTIME140.DLL"), content).unwrap();
            copy_missing_dlls(&mesh, &windows, &to).unwrap();
            assert_eq!(std::fs::read_to_string(&lent).unwrap(), content);
        }
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1);
    }

    #[test]
    fn goose_is_started_in_the_folder_on_this_mesh_only() {
        let folder = Path::new(r"C:\it's 100% & (mine)");
        let command = command(
            Path::new(r"C:\Goose\Goose.exe"),
            Path::new(r"C:\profile"),
            folder,
            1234,
            "auto",
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                OsStr::new(r"--user-data-dir=C:\profile\desktop"),
                OsStr::new("--dir"),
                folder.as_os_str()
            ]
        );
        let set = |name: &str| {
            command
                .get_envs()
                .find(|(key, _)| *key == name)
                .and_then(|(_, value)| value)
        };
        assert_eq!(set("GOOSE_PATH_ROOT"), Some(OsStr::new(r"C:\profile")));
        assert_eq!(
            set("OPENAI_HOST"),
            Some(OsStr::new("http://127.0.0.1:1234"))
        );
        assert_eq!(set("GOOSE_DISABLE_KEYRING"), Some(OsStr::new("1")));
        assert_eq!(set("GOOSE_MODEL"), Some(OsStr::new("auto")));
        assert!(command
            .get_envs()
            .any(|(key, value)| key == "BUZZ_PRIVATE_KEY" && value.is_none()));
    }
}
