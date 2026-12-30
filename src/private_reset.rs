//! Explicit private-state retirement, only after verified engine shutdown.
//! A durable marker prevents startup after partial deletion or failed settings save.
use std::path::{Path, PathBuf};

/// The engine writes it when it joins somebody else's private Mesh.
const MEMBERSHIP: &str = "mesh-adopted-membership.json";
const STATE: [&str; 4] = [
    "mesh-id",
    "mesh-genesis-policy.json",
    MEMBERSHIP,
    "last-mesh",
];
const MARKER: &str = "private-reset-pending";
const OTHER_RUNTIME: &str =
    "Another Mesh runtime is active. Quit it before resetting this shared profile.";

/// Whether this computer has been in this private Mesh of somebody else, and may
/// still come back to it. The engine remembers only the last one.
pub fn joined_before(profile: &Path, mesh: &str) -> bool {
    std::fs::read(profile.join(MEMBERSHIP))
        .ok()
        .and_then(|saved| serde_json::from_slice::<serde_json::Value>(&saved).ok())
        .is_some_and(|saved| saved["mesh_id"].as_str() == Some(mesh))
}

pub fn pending(launcher: &Path) -> bool {
    // A dangling link must also block startup.
    !matches!(std::fs::symlink_metadata(launcher.join(MARKER)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

pub fn validate_default_profile() -> Result<PathBuf, String> {
    let profile = crate::settings::mesh_profile()?;
    let key = mesh_llm_sdk::identity::default_node_key_path().map_err(|e| e.to_string())?;
    if key != profile.join("key") {
        return Err(
            "Reset is unavailable with a custom node-key path. No private state was changed."
                .into(),
        );
    }
    Ok(profile)
}

/// Refuse remaining tracked engines rather than interfering with another app.
pub fn ensure_no_runtime() -> Result<(), String> {
    for root in runtime_roots()? {
        check_runtime_locks(&root)?;
    }
    Ok(())
}

/// The selected root and the standard ones, because CLI/Buzz can use either.
pub(crate) fn runtime_roots() -> Result<Vec<PathBuf>, String> {
    let mut roots = vec![crate::settings::mesh_profile()?.join("runtime")];
    if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR") {
        roots.push(PathBuf::from(xdg).join("mesh-llm/runtime"));
    }
    if let Some(root) = std::env::var_os("MESH_LLM_RUNTIME_ROOT") {
        roots.push(PathBuf::from(root));
    }
    Ok(roots)
}

/// The same while the engine of this app runs, its console on port `ours`: a
/// reset stops it and turns payments off before it looks, too late to refuse.
pub fn ensure_no_other_runtime(ours: u16) -> Result<(), String> {
    for root in runtime_roots()? {
        check_other_runtimes(&root, ours)?;
    }
    Ok(())
}

fn check_other_runtimes(root: &Path, ours: u16) -> Result<(), String> {
    for engine in live_engines(root)? {
        if console_port(&engine?) != Some(ours) {
            return Err(OTHER_RUNTIME.into());
        }
    }
    Ok(())
}

/// The port of the console of the engine in this folder, once it has one.
pub(crate) fn console_port(engine: &Path) -> Option<u16> {
    let owner = std::fs::read(engine.join("owner.json")).ok()?;
    let owner: serde_json::Value = serde_json::from_slice(&owner).ok()?;
    owner["api_port"].as_u64()?.try_into().ok()
}

fn check_runtime_locks(root: &Path) -> Result<(), String> {
    match live_engines(root)?.into_iter().next() {
        None => Ok(()),
        // One that cannot be read may be running: a reset does not guess.
        Some(Err(e)) => Err(e),
        Some(Ok(_)) => Err(OTHER_RUNTIME.into()),
    }
}

/// The folders of the engines running from this root, and an error for each
/// entry that cannot be read.
pub(crate) fn live_engines(root: &Path) -> Result<Vec<Result<PathBuf, String>>, String> {
    match std::fs::read_dir(root) {
        Ok(entries) => Ok(entries.filter_map(live_engine).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// The folder of an engine, if `entry` is one and it runs.
fn live_engine(entry: std::io::Result<std::fs::DirEntry>) -> Option<Result<PathBuf, String>> {
    let held = entry.and_then(|entry| {
        let folder = entry.file_type()?.is_dir();
        let held = folder && engine_holds(&entry.path().join("lock"))?;
        Ok(held.then(|| entry.path()))
    });
    match held {
        Ok(engine) => engine.map(Ok),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(e.to_string())),
    }
}

/// Whether a live engine holds this instance file. The system lets go of it
/// when the engine ends, however it ends.
#[cfg(not(windows))]
fn engine_holds(lock: &Path) -> std::io::Result<bool> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)?;
    Ok(fs2::FileExt::try_lock_exclusive(&file).is_err())
}

/// On Windows the engine takes no lock, but keeps the file open for as long as
/// it runs. Asking for the file alone is refused while anyone has it open. A
/// virus scan opens files too, only briefly, so a refusal is asked again.
#[cfg(windows)]
fn engine_holds(lock: &Path) -> std::io::Result<bool> {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARING_VIOLATION: i32 = 32;
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(lock)
        {
            Ok(_) => return Ok(false),
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

pub fn retire(profile: &Path, launcher: &Path) -> Result<(), String> {
    // Validate every entry before mutating anything. Never follow links.
    for name in STATE {
        match std::fs::symlink_metadata(profile.join(name)) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(format!("{name} is not a regular file")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    if !pending(launcher) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(launcher.join(MARKER))
            .map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        sync_directory(launcher)?;
    }
    for name in STATE {
        match std::fs::remove_file(profile.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    if profile.exists() {
        sync_directory(profile)?;
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    std::fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Call only after launcher defaults have been saved successfully.
pub fn finish(launcher: &Path) -> Result<(), String> {
    sync_directory(launcher)?;
    std::fs::remove_file(launcher.join(MARKER)).map_err(|e| e.to_string())?;
    sync_directory(launcher)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_mesh_that_was_joined_is_known() {
        let profile = tempfile::tempdir().unwrap();
        assert!(!joined_before(profile.path(), "ours"));
        let saved = r#"{"mesh_id":"ours","policy_hash":"","peer_addrs":[]}"#;
        std::fs::write(profile.path().join(MEMBERSHIP), saved).unwrap();
        assert!(joined_before(profile.path(), "ours"));
        assert!(!joined_before(profile.path(), "theirs"));
    }

    #[test]
    fn retires_only_mesh_state_and_can_resume_after_interruption() {
        let profile = tempfile::tempdir().unwrap();
        let launcher = tempfile::tempdir().unwrap();
        let kept = [
            "owner-keystore.json",
            "node-ownership.json",
            "key",
            "wallet.json",
            "config.toml",
            "model.gguf",
        ];
        for name in STATE.into_iter().chain(kept) {
            std::fs::write(profile.path().join(name), name).unwrap();
        }
        retire(profile.path(), launcher.path()).unwrap();
        assert!(pending(launcher.path()));
        for name in STATE {
            assert!(!profile.path().join(name).exists());
        }
        for name in kept {
            assert_eq!(
                std::fs::read(profile.path().join(name)).unwrap(),
                name.as_bytes()
            );
        }
        retire(profile.path(), launcher.path()).unwrap();
        finish(launcher.path()).unwrap();
        assert!(!pending(launcher.path()));
    }
    #[test]
    fn settings_save_failure_keeps_startup_blocked_until_retry() {
        let profile = tempfile::tempdir().unwrap();
        let launcher = tempfile::tempdir().unwrap();
        std::fs::write(profile.path().join("mesh-id"), "old").unwrap();
        retire(profile.path(), launcher.path()).unwrap();
        std::fs::create_dir(launcher.path().join("launcher.json")).unwrap();
        let defaults = crate::settings::Settings::default();
        assert!(defaults.save(launcher.path()).is_err());
        assert!(pending(launcher.path()));
        std::fs::remove_dir(launcher.path().join("launcher.json")).unwrap();
        retire(profile.path(), launcher.path()).unwrap();
        defaults.save(launcher.path()).unwrap();
        finish(launcher.path()).unwrap();
        assert!(!pending(launcher.path()));
        assert_eq!(
            crate::settings::Settings::load(launcher.path())
                .unwrap()
                .connection,
            crate::settings::Connection::Automatic
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_state_never_removes_its_target() {
        let profile = tempfile::tempdir().unwrap();
        let launcher = tempfile::tempdir().unwrap();
        let target = profile.path().join("wallet.json");
        std::fs::write(&target, "preserve").unwrap();
        std::os::unix::fs::symlink(&target, profile.path().join("mesh-id")).unwrap();
        assert!(retire(profile.path(), launcher.path()).is_err());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "preserve");
        assert!(!pending(launcher.path()));
    }

    #[test]
    fn invalid_entry_leaves_everything_untouched() {
        let profile = tempfile::tempdir().unwrap();
        let launcher = tempfile::tempdir().unwrap();
        std::fs::write(profile.path().join("mesh-id"), "old").unwrap();
        std::fs::create_dir(profile.path().join("last-mesh")).unwrap();
        assert!(retire(profile.path(), launcher.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(profile.path().join("mesh-id")).unwrap(),
            "old"
        );
        assert!(!pending(launcher.path()));
    }
    /// Lets a lock go at once. Closing the file is not enough on Unix: a program
    /// that another test starts right then holds it too, until it is running.
    fn end(lock: std::fs::File) {
        fs2::FileExt::unlock(&lock).unwrap();
    }

    #[test]
    fn live_runtime_lock_blocks_reset() {
        let root = tempfile::tempdir().unwrap();
        let instance = root.path().join("123");
        std::fs::create_dir(&instance).unwrap();
        let file = std::fs::File::create(instance.join("lock")).unwrap();
        fs2::FileExt::lock_exclusive(&file).unwrap();
        assert!(check_runtime_locks(root.path()).is_err());
        end(file);
        assert!(check_runtime_locks(root.path()).is_ok());
    }

    #[test]
    fn our_own_runtime_is_the_only_one_a_reset_may_start_beside() {
        let root = tempfile::tempdir().unwrap();
        let live = |id: &str, port: Option<u16>| {
            let instance = root.path().join(id);
            std::fs::create_dir(&instance).unwrap();
            if let Some(port) = port {
                let owner = format!(r#"{{"api_port":{port}}}"#);
                std::fs::write(instance.join("owner.json"), owner).unwrap();
            }
            let file = std::fs::File::create(instance.join("lock")).unwrap();
            fs2::FileExt::lock_exclusive(&file).unwrap();
            file
        };
        let check = || check_other_runtimes(root.path(), 3232);
        let _ours = live("1", Some(3232));
        assert_eq!(check(), Ok(()));
        for (id, port) in [("2", Some(3131)), ("3", None)] {
            let other = live(id, port);
            assert_eq!(check(), Err(OTHER_RUNTIME.into()), "{port:?}");
            end(other);
            assert_eq!(check(), Ok(()));
        }
    }

    #[test]
    fn a_runtime_that_cannot_be_read_blocks_reset() {
        let root = tempfile::tempdir().unwrap();
        // A folder where the lock should be.
        std::fs::create_dir_all(root.path().join("123/lock")).unwrap();
        assert!(check_runtime_locks(root.path()).is_err());
    }

    /// The engine opens its file on Windows without locking it.
    #[cfg(windows)]
    #[test]
    fn an_open_runtime_file_blocks_reset_without_a_lock() {
        let root = tempfile::tempdir().unwrap();
        let instance = root.path().join("123");
        std::fs::create_dir(&instance).unwrap();
        let file = std::fs::File::create(instance.join("lock")).unwrap();
        assert!(check_runtime_locks(root.path()).is_err());
        drop(file);
        assert!(check_runtime_locks(root.path()).is_ok());
    }
}
