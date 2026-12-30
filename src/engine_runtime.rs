//! The part of the engine that drives this machine's graphics card or
//! processor. The Mac app carries its own. Elsewhere the one that fits is
//! fetched from the engine's own release the first time this machine shares:
//! the embedded engine only loads one that is already there, so without this
//! step sharing never starts.
use mesh_llm_sdk::native_runtime as native;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Written by the engine process while it downloads, read by the tray.
const FILE: &str = "engine-download.json";

/// What this app downloaded. The `mesh-llm` command keeps its own in the same
/// folder, so only these are removed once a newer engine has taken their place.
const OURS: &str = "engine-files.json";

/// The engine's own switch, stronger than its config: `1` keeps it from
/// downloading and `0` lets it.
const NO_DOWNLOAD: &str = "MESH_LLM_NO_RUNTIME_DOWNLOAD";

/// Another program may be installing too: a folder younger than this can still
/// be waiting for its manifest.
const STILL_COPYING: Duration = Duration::from_secs(5 * 60);

/// The installer gives a download ten minutes. One that used them up was not
/// refused: this connection is too slow for the 400 to 900 MB that an NVIDIA or
/// AMD card asks for.
const TOO_SLOW: Duration = Duration::from_secs(590);

/// Drives the same cards, and is ten times smaller.
const SMALLER: &str = "vulkan";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Download {
    runtime: String,
    /// `None` when the server does not say how big the file is.
    percent: Option<u64>,
    /// It could not be fetched, and the engine stopped there.
    #[serde(default)]
    failed: bool,
}

/// What the user can do about a download that failed. mesh.log has the details.
pub const FAILED: &str =
    "Could not download the engine files. Check your connection and disk space.";

pub fn progress_file(root: &Path) -> PathBuf {
    root.join(FILE)
}

fn read(root: &Path) -> Option<Download> {
    serde_json::from_slice(&std::fs::read(progress_file(root)).ok()?).ok()
}

fn report(file: &Path, download: &Download) {
    if let Ok(text) = serde_json::to_vec(download) {
        let _ = std::fs::write(file, text);
    }
}

/// One status line while a download runs, `None` otherwise.
pub fn status(root: &Path) -> Option<String> {
    read(root).filter(|d| !d.failed).map(describe)
}

/// Whether the last engine stopped because it could not get its files.
pub fn failed(root: &Path) -> bool {
    read(root).is_some_and(|d| d.failed)
}

fn describe(download: Download) -> String {
    let id = download.runtime.to_ascii_lowercase();
    let part = [
        ("cuda", "NVIDIA support"),
        ("rocm", "AMD support"),
        ("vulkan", "Vulkan support"),
    ]
    .into_iter()
    .find(|(kind, _)| id.contains(kind))
    .map_or("engine files", |(_, part)| part);
    match download.percent {
        Some(100) => format!("Installing {part}…"),
        Some(percent) => format!("Getting {part}, {percent}%"),
        None => format!("Getting {part}…"),
    }
}

/// What the user's engine config says about the runtime.
#[derive(Debug, PartialEq)]
enum Wanted {
    Fetch(native::RuntimeSelection),
    /// Downloads are off, or an exact version is pinned: theirs to install.
    LeftToUser,
}

fn wanted(config: &str, no_download: Option<&OsStr>) -> Wanted {
    // It may be the one that says no to downloads. The engine refuses to start
    // on it, and says why.
    let Ok(config) = toml::from_str::<toml::Value>(config) else {
        return Wanted::LeftToUser;
    };
    let table = config
        .get("runtime")
        .and_then(|runtime| runtime.get("native_runtime"));
    let text = |key: &str| table?.get(key)?.as_str();
    let off = match no_download {
        // The engine refuses to start on any value but these two, and says so.
        Some(switch) => switch != "0",
        None => table.and_then(|t| t.get("download")?.as_bool()) == Some(false),
    };
    if off || text("mesh_version").is_some() || text("skippy_abi").is_some() {
        return Wanted::LeftToUser;
    }
    // A backend nobody ships still goes through: the download's error names it.
    native::RuntimeSelection::parse(text("selection")).map_or(Wanted::LeftToUser, Wanted::Fetch)
}

/// Fetch the runtime this machine needs, unless a usable one is installed.
pub async fn ensure(profile: &Path, progress: Option<PathBuf>) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    let config = match std::fs::read_to_string(profile.join("config.toml")) {
        Ok(config) => config,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // The engine reads it next, and names the problem.
        Err(_) => return Ok(()),
    };
    let Wanted::Fetch(selection) = wanted(&config, std::env::var_os(NO_DOWNLOAD).as_deref()) else {
        return Ok(());
    };
    let mut found = installed(&selection)?;
    if found != Installed::Fits && other_install_ended(progress.as_deref()).await {
        found = installed(&selection)?;
    }
    let ours = progress.as_ref().map(|file| file.with_file_name(OURS));
    if found == Installed::Fits {
        remove_earlier(ours.as_deref());
        return Ok(());
    }
    let mut options = native::mesh_native_runtime_install_options();
    options.selection = selection;
    options.skippy_abi_version = Some(native::current_skippy_abi_version());
    if let Some(file) = progress.clone() {
        let last = AtomicU64::new(u64::MAX);
        options.progress = Some(Arc::new(move |p: native::NativeRuntimeDownloadProgress| {
            let percent = p
                .total_bytes
                .filter(|total| *total > 0)
                .map(|total| p.downloaded_bytes * 100 / total);
            // One small write per percent, not one per network packet.
            if last.swap(percent.unwrap_or(0), Ordering::Relaxed) == percent.unwrap_or(0) {
                return;
            }
            let download = Download {
                runtime: p.native_runtime_id,
                percent,
                failed: false,
            };
            report(&file, &download);
        }));
    }
    let begun = Instant::now();
    let mut fetched = native::install_native_runtime(options.clone()).await;
    if let (Err(e), Some(smaller)) = (&fetched, smaller(&options.selection, begun.elapsed())) {
        eprintln!("Too slow a connection, trying {SMALLER} instead: {e:#}");
        options.selection = smaller;
        if let Ok(outcome) = native::install_native_runtime(options).await {
            fetched = Ok(outcome);
        }
    }
    if let Some(file) = &progress {
        let _ = std::fs::remove_file(file);
    }
    match fetched {
        Ok(outcome) => {
            eprintln!("Engine runtime ready: {}", outcome.runtime.path.display());
            let new = Ours {
                release: outcome.runtime.release_version,
                id: outcome.runtime.native_runtime_id,
            };
            // Under any other name it would pass for an earlier one.
            if new.release == native::current_runtime_release() {
                if let Some(file) = &ours {
                    remember(file, new);
                }
            }
            remove_earlier(ours.as_deref());
            Ok(())
        }
        Err(e) if found == Installed::ProcessorOnly => {
            eprintln!("Sharing from the processor, graphics support is unavailable: {e:#}");
            Ok(())
        }
        Err(e) => {
            // Nothing published fits this machine: its connection is not why,
            // and the usual message leads to the startup details.
            let nothing_fits = e.is::<native::NativeRuntimeResolutionError>();
            if let Some(file) = progress.filter(|_| !nothing_fits) {
                let failed = Download {
                    failed: true,
                    ..Default::default()
                };
                report(&file, &failed);
            }
            Err(format!("could not get the engine files for this PC: {e:#}"))
        }
    }
}

/// Waits for an install that still runs, or was cut a moment ago: beside its
/// folder the installer would refuse ours, once all of it is downloaded.
/// Returns whether there was one.
async fn other_install_ended(progress: Option<&Path>) -> bool {
    let Ok(cache) = native::default_native_runtime_cache() else {
        return false;
    };
    let patience = Instant::now() + STILL_COPYING;
    let mut waited = false;
    while remove_broken_installs(&cache, STILL_COPYING) && Instant::now() < patience {
        if let Some(file) = progress {
            report(file, &Download::default());
        }
        waited = true;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if let Some(file) = progress.filter(|_| waited) {
        let _ = std::fs::remove_file(file);
    }
    waited
}

/// What to download instead of `asked`, which failed after `spent`: the same
/// again would fail the same way, after as many megabytes. A choice the user
/// made is kept.
fn smaller(asked: &native::RuntimeSelection, spent: Duration) -> Option<native::RuntimeSelection> {
    (*asked == native::RuntimeSelection::Recommended && spent >= TOO_SLOW)
        .then(|| native::RuntimeSelection::parse(Some(SMALLER)).ok())
        .flatten()
}

/// An install that was cut leaves a folder without its manifest. One that lost
/// a file since, to an antivirus for example, no longer matches its own. The
/// engine uses neither, and the installer refuses both from then on
/// (Mesh-LLM/skippy#582). Returns whether one is left that is still being
/// copied, as far as one can tell.
fn remove_broken_installs(cache: &native::NativeRuntimeCache, older_than: Duration) -> bool {
    let release = native::current_runtime_release();
    let here = cache.root().join(release);
    let mut copying = false;
    let broken = cache.installed_lenient().map(|scan| scan.skipped);
    for path in broken.into_iter().flatten().map(|skipped| skipped.path) {
        let Some(name) = path.file_name().filter(|_| path.starts_with(&here)) else {
            continue;
        };
        let manifest = path.join(native::NATIVE_RUNTIME_MANIFEST_FILE);
        // It is written last.
        let cut = matches!(manifest.try_exists(), Ok(false));
        let changed = path.metadata().and_then(|meta| meta.modified()).ok();
        let age = changed.and_then(|at| at.elapsed().ok());
        if cut && age.is_none_or(|age| age < older_than) {
            copying = true;
            continue;
        }
        match cache.remove(release, &name.to_string_lossy()) {
            Ok(_) => eprintln!("Removed an unusable install: {}", path.display()),
            Err(e) => eprintln!("Could not remove {}: {e:#}", path.display()),
        }
    }
    copying
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Ours {
    release: String,
    id: String,
}

fn downloaded(file: &Path) -> Vec<Ours> {
    std::fs::read(file)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

fn write_downloaded(file: &Path, list: &[Ours]) {
    if let Ok(text) = serde_json::to_vec(list) {
        let _ = std::fs::write(file, text);
    }
}

fn remember(file: &Path, new: Ours) {
    let mut list = downloaded(file);
    if !list.contains(&new) {
        list.push(new);
        write_downloaded(file, &list);
    }
}

/// Each engine brings its own files, 400 to 900 MB of them for some cards.
fn remove_earlier(ours: Option<&Path>) {
    if let (Some(file), Ok(cache)) = (ours, native::default_native_runtime_cache()) {
        remove_all_but(&cache, file, native::current_runtime_release());
    }
}

/// Remove the engine files this app downloaded, when it is uninstalled. Not the
/// ones another program runs, or that came from elsewhere.
pub fn remove_ours(root: &Path) {
    let file = root.join(OURS);
    if let Ok(cache) = native::default_native_runtime_cache() {
        remove_all_but(&cache, &file, "");
    }
}

fn remove_all_but(cache: &native::NativeRuntimeCache, file: &Path, current: &str) {
    let list = downloaded(file);
    let mut left = list.clone();
    left.retain(|old| {
        if old.release == current {
            return true;
        }
        let dir = cache.runtime_dir(&old.release, &old.id);
        // Tried again at the next start.
        if in_use(&dir) {
            return true;
        }
        match cache.remove(&old.release, &old.id) {
            Ok(removed) => {
                if removed {
                    eprintln!("Removed the files of an earlier engine: {}", dir.display());
                }
                // Only goes if nothing else is in it.
                let _ = std::fs::remove_dir(cache.root().join(&old.release));
                false
            }
            Err(e) => {
                eprintln!("Could not remove {}: {e:#}", dir.display());
                true
            }
        }
    });
    if left != list {
        write_downloaded(file, &left);
    }
}

/// Windows lets nobody write to a library that a program has loaded. It would
/// not let it be removed either, only the files around it.
fn in_use(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                in_use(&path)
            } else {
                std::fs::OpenOptions::new().write(true).open(path).is_err()
            }
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Installed {
    Missing,
    /// It runs, but leaves this machine's graphics card idle.
    ProcessorOnly,
    Fits,
}

/// What the engine would pick here without a download, by its own rules.
fn installed(selection: &native::RuntimeSelection) -> Result<Installed, String> {
    let here = native::default_native_runtime_cache()
        .and_then(|cache| native::discover_local_native_runtimes(&[], &cache))
        .map_err(|e| format!("{e:#}"))?;
    if here.is_empty() {
        return Ok(Installed::Missing);
    }
    let host = native::host_runtime_profile();
    let pick = native::startup::select_local_native_runtime(
        &here,
        &host,
        native::current_runtime_release(),
        Some(&native::current_skippy_abi_version()),
        selection,
    );
    Ok(match pick {
        None => Installed::Missing,
        Some(runtime) if runtime.flavor == "cpu" && !host.gpus.is_empty() => {
            Installed::ProcessorOnly
        }
        Some(_) => Installed::Fits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_reads_as_one_short_line() {
        let line = |runtime: &str, percent| {
            describe(Download {
                runtime: runtime.into(),
                percent,
                failed: false,
            })
        };
        assert_eq!(
            line("windows-x86_64-cuda13", Some(7)),
            "Getting NVIDIA support, 7%"
        );
        assert_eq!(
            line("windows-x86_64-rocm", Some(99)),
            "Getting AMD support, 99%"
        );
        assert_eq!(
            line("windows-x86_64-vulkan", None),
            "Getting Vulkan support…"
        );
        assert_eq!(
            line("linux-x86_64-cpu", Some(100)),
            "Installing engine files…"
        );
        // The menu shows 28 characters.
        assert!(line("cuda12", Some(99)).chars().count() <= 28);
    }

    #[test]
    fn no_download_file_means_no_download() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(status(root.path()), None);
        std::fs::write(progress_file(root.path()), "{").unwrap();
        assert_eq!(status(root.path()), None);
        std::fs::write(
            progress_file(root.path()),
            r#"{"runtime":"windows-x86_64-vulkan","percent":42}"#,
        )
        .unwrap();
        assert_eq!(
            status(root.path()).as_deref(),
            Some("Getting Vulkan support, 42%")
        );
        assert!(!failed(root.path()));
    }

    #[test]
    fn a_download_that_failed_is_told_apart_from_one_that_runs() {
        let root = tempfile::tempdir().unwrap();
        assert!(!failed(root.path()));
        let gone = Download {
            failed: true,
            ..Default::default()
        };
        report(&progress_file(root.path()), &gone);
        assert!(failed(root.path()));
        assert_eq!(status(root.path()), None);
    }

    #[test]
    fn the_users_own_runtime_choices_win() {
        use native::RuntimeSelection::Recommended;
        let table = |line: &str| wanted(&format!("[runtime.native_runtime]\n{line}\n"), None);
        assert_eq!(wanted("", None), Wanted::Fetch(Recommended));
        assert_eq!(
            wanted("[gpu]\nparallel = 2\n", None),
            Wanted::Fetch(Recommended)
        );
        assert_eq!(table("download = true"), Wanted::Fetch(Recommended));
        assert_ne!(table("selection = \"vulkan\""), Wanted::Fetch(Recommended));
        assert_ne!(table("selection = \"vulkan\""), Wanted::LeftToUser);
        assert_eq!(table("download = false"), Wanted::LeftToUser);
        assert_eq!(table("skippy_abi = \"0.1.26\""), Wanted::LeftToUser);
        assert_eq!(table("mesh_version = \"0.81.0\""), Wanted::LeftToUser);
        // A mistake elsewhere in the file does not turn downloads back on.
        assert_eq!(table("download = false\n["), Wanted::LeftToUser);
    }

    #[test]
    fn an_earlier_engine_goes_only_if_this_app_downloaded_it_and_nobody_runs_it() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(OURS);
        let cache = native::NativeRuntimeCache::new(root.path().join("cache"));
        let add = |release: &str, id: &str| {
            let dir = cache.runtime_dir(release, id);
            std::fs::create_dir_all(dir.join("lib")).unwrap();
            let library = dir.join("lib").join("engine.dll");
            std::fs::write(&library, "x").unwrap();
            library
        };
        let ours = |release: &str, id: &str| {
            let ours = Ours {
                release: release.into(),
                id: id.into(),
            };
            remember(&file, ours.clone());
            ours
        };
        let (old, theirs) = (add("1.0.0", "cuda"), add("1.0.0", "cpu"));
        let (alone, now) = (add("1.1.0", "cuda"), add("2.0.0", "cuda"));
        ours("1.0.0", "cuda");
        ours("1.1.0", "cuda");
        let current = ours("2.0.0", "cuda");

        remove_all_but(&cache, &file, "2.0.0");
        assert!(!old.exists() && !alone.exists());
        assert!(theirs.exists() && now.exists());
        assert!(!cache.root().join("1.1.0").exists(), "nothing else in it");
        assert_eq!(downloaded(&file), [current]);
        // Uninstalled: none is current any more.
        remove_all_but(&cache, &file, "");
        assert!(theirs.exists() && !now.exists());
        assert!(downloaded(&file).is_empty());

        // A list somebody edited names nothing outside the folder.
        ours("..", "elsewhere");
        let outside = root.path().join("elsewhere");
        std::fs::create_dir(&outside).unwrap();
        remove_all_but(&cache, &file, "2.0.0");
        assert!(outside.exists());

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let old = add("1.0.0", "cuda");
            let beside = old.with_file_name("other.dll");
            std::fs::write(&beside, "x").unwrap();
            ours("1.0.0", "cuda");
            // FILE_SHARE_READ, as for a library that is loaded.
            let mut loaded = std::fs::OpenOptions::new();
            let loaded = loaded.read(true).share_mode(1).open(&old).unwrap();
            remove_all_but(&cache, &file, "2.0.0");
            assert!(old.exists() && beside.exists(), "whole or not at all");
            drop(loaded);
            remove_all_but(&cache, &file, "2.0.0");
            assert!(!old.exists());
        }
    }

    #[test]
    fn a_folder_without_a_manifest_is_left_while_it_may_still_be_copied() {
        let root = tempfile::tempdir().unwrap();
        let cache = native::NativeRuntimeCache::new(root.path());
        let cut = cache.runtime_dir(native::current_runtime_release(), "cut");
        std::fs::create_dir_all(cut.join("lib")).unwrap();
        assert!(remove_broken_installs(&cache, STILL_COPYING));
        assert!(cut.exists(), "somebody may still be copying it");
        assert!(!remove_broken_installs(&cache, Duration::ZERO));
        assert!(!cut.exists());
    }

    #[test]
    fn an_install_that_lost_a_file_goes_and_a_whole_one_stays() {
        let root = tempfile::tempdir().unwrap();
        let cache = native::NativeRuntimeCache::new(root.path());
        let release = native::current_runtime_release();
        let [whole, damaged, older] = [(release, "whole"), (release, "damaged"), ("0.1.0", "old")]
            .map(|(release, id)| {
                let folder = cache.runtime_dir(release, id);
                std::fs::create_dir_all(folder.join("lib")).unwrap();
                std::fs::write(folder.join("lib").join("engine.dll"), "engine").unwrap();
                let manifest = serde_json::json!({"runtime": {
                    "id": id,
                    "mesh_version": release,
                    "skippy_abi": "0.1.91",
                    "platform": {"os": "windows", "arch": "x86_64"},
                    "backend": {"kind": "cpu"},
                    "libraries": ["lib/engine.dll"],
                    "files": {"lib/engine.dll": "ed9f6f25068608efd412958da4dfc19328ca3511251fa6d5f9c42baf230e32f8"},
                }});
                let file = folder.join(native::NATIVE_RUNTIME_MANIFEST_FILE);
                std::fs::write(file, manifest.to_string()).unwrap();
                folder
            });
        for folder in [&damaged, &older] {
            std::fs::remove_file(folder.join("lib").join("engine.dll")).unwrap();
        }
        assert!(!remove_broken_installs(&cache, STILL_COPYING));
        assert!(whole.exists() && !damaged.exists());
        assert!(older.exists(), "another version's is not ours to judge");
    }

    #[test]
    fn a_download_that_ran_out_of_time_is_not_tried_again_whole() {
        use native::RuntimeSelection::Recommended;
        let vulkan = native::RuntimeSelection::parse(Some("vulkan")).unwrap();
        assert_eq!(smaller(&Recommended, TOO_SLOW), Some(vulkan.clone()));
        let refused = Duration::from_secs(20);
        assert_eq!(smaller(&Recommended, refused), None, "try the same again");
        let cuda = native::RuntimeSelection::parse(Some("cuda")).unwrap();
        for theirs in [cuda, vulkan] {
            assert_eq!(smaller(&theirs, TOO_SLOW), None);
        }
    }

    #[test]
    fn the_engines_download_switch_wins_over_its_config() {
        let switch = |config: &str, value: &str| wanted(config, Some(OsStr::new(value)));
        let off = "[runtime.native_runtime]\ndownload = false\n";
        let fetch = Wanted::Fetch(native::RuntimeSelection::Recommended);
        assert_eq!(switch("", "1"), Wanted::LeftToUser);
        assert_eq!(switch("", "0"), fetch);
        assert_eq!(switch(off, "0"), fetch);
        // The engine stops on this one and names it.
        assert_eq!(switch("", "yes"), Wanted::LeftToUser);
        // A pinned version stays theirs to install.
        let pinned = "[runtime.native_runtime]\nmesh_version = \"0.81.0\"\n";
        assert_eq!(switch(pinned, "0"), Wanted::LeftToUser);
    }
}
