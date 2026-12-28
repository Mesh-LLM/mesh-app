//! The model this computer shares comes from Hugging Face, once. The engine
//! only names it when the whole file is there, minutes to an hour later, and
//! gives up for good when Hugging Face does not answer.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Left free on the disk of the models, for a model's small companion files and
/// for everything else on this computer.
const SPARE: u64 = 2_000_000_000;

/// Where the engine keeps models, by the same rules.
fn hub(var: impl Fn(&str) -> Option<OsString>, cache: Option<PathBuf>) -> Option<PathBuf> {
    let path = |name| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    path("HF_HUB_CACHE")
        .or_else(|| path("HUGGINGFACE_HUB_CACHE"))
        .or_else(|| path("HF_HOME").map(|home| home.join("hub")))
        .or_else(|| {
            let cache = path("XDG_CACHE_HOME").or(cache)?;
            Some(cache.join("huggingface").join("hub"))
        })
}

/// The folder the user chose, which the engine is given too.
static CHOSEN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Look for models in `folder` from now on; `None` = the usual one.
pub fn keep_in(folder: Option<PathBuf>) {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = folder;
}

pub fn our_hub() -> Option<PathBuf> {
    let chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    chosen.or_else(|| hub(|name| std::env::var_os(name), dirs::cache_dir()))
}

/// Whether models can go to `folder`, or why not.
pub fn can_keep_in(folder: &Path) -> Result<(), String> {
    #[cfg(windows)]
    if let Some((on_network, files)) = drive_of(folder) {
        drive_fits(on_network, &files)?;
    }
    let probe = folder.join(format!(".mesh-{}", std::process::id()));
    std::fs::write(&probe, b"")
        .and_then(|()| std::fs::remove_file(&probe))
        .map_err(|e| format!("Mesh can't write to {}: {e}", folder.display()))
}

#[cfg(any(windows, test))]
fn drive_fits(on_network: bool, files: &str) -> Result<(), String> {
    if on_network {
        // Windows takes up to a minute to say that such a folder is gone.
        return Err("Choose a folder on a drive of this PC, not on the network.".into());
    }
    if matches!(files, "FAT" | "FAT32") {
        return Err(format!(
            "This drive can't hold files over 4 GB ({files}), and most models are larger."
        ));
    }
    Ok(())
}

/// Whether the drive of `folder` is on the network, and how it keeps files.
#[cfg(windows)]
fn drive_of(folder: &Path) -> Option<(bool, String)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };
    const DRIVE_REMOTE: u32 = 4;
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut drive = vec![0u16; folder.len() + 2];
    let mut files = [0u16; 32];
    // SAFETY: `folder` ends with a zero, and both buffers are given with their
    // length. The other results are not asked for.
    unsafe {
        if GetVolumePathNameW(folder.as_ptr(), drive.as_mut_ptr(), drive.len() as u32) == 0 {
            return None;
        }
        if GetDriveTypeW(drive.as_ptr()) == DRIVE_REMOTE {
            return Some((true, String::new()));
        }
        let ok = GetVolumeInformationW(
            drive.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            files.as_mut_ptr(),
            files.len() as u32,
        );
        if ok == 0 {
            return None;
        }
    }
    let end = files.iter().position(|unit| *unit == 0)?;
    Some((false, String::from_utf16_lossy(&files[..end])))
}

/// The folder of `model` in `hub`, and the hash and size of its file.
fn file_of(hub: &Path, model: &str) -> Option<(PathBuf, &'static str, u64)> {
    let rung = crate::app_config::LADDER
        .iter()
        .find(|r| r.model == model)?;
    let repo = model.split('@').next()?.replace('/', "--");
    Some((
        hub.join(format!("models--{repo}")),
        rung.file.0,
        rung.file.1,
    ))
}

fn length(file: impl AsRef<Path>) -> Option<u64> {
    std::fs::metadata(file).ok().map(|m| m.len())
}

/// How much of `model` is on this computer, while it downloads. The file has
/// its hash for a name until it is whole, and is written from start to end.
pub fn progress(model: &str) -> Option<String> {
    progress_in(&our_hub()?, model)
}

fn progress_in(hub: &Path, model: &str) -> Option<String> {
    let (folder, hash, size) = file_of(hub, model)?;
    let part = length(folder.join("blobs").join(format!("{hash}.incomplete")))?;
    let done = part.min(size) * 100 / size;
    Some(format!("{done}% of {:.1} GB", size as f64 / 1e9))
}

/// Bytes of the models that are downloading, for telling whether more come in.
/// Of any model: the engine's own config can name others than this app does.
pub fn coming_in() -> u64 {
    our_hub().map_or(0, |hub| coming_in_to(&hub))
}

fn coming_in_to(hub: &Path) -> u64 {
    let list = |folder: &Path| {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        files.map(|file| file.path())
    };
    list(hub)
        .flat_map(|model| list(&model.join("blobs")))
        .filter(|file| file.extension().is_some_and(|e| e == "incomplete"))
        .filter_map(length)
        .sum()
}

/// How many GB to free before the rest of `model` can be downloaded. `None`
/// when there is room, when it is here, and when that cannot be told. Nothing
/// else looks: the engine would fill the disk, fail, and start over.
pub fn missing_space(model: &str) -> Option<u64> {
    // macOS counts less than it would free for a download.
    if cfg!(target_os = "macos") {
        return None;
    }
    let hub = our_hub()?;
    let left = left_in(&hub, model)?;
    // The first model also makes the folders.
    let there = hub.ancestors().find(|folder| folder.is_dir())?;
    short_by(left, fs2::available_space(there).ok()?)
}

fn left_in(hub: &Path, model: &str) -> Option<u64> {
    let (folder, hash, size) = file_of(hub, model)?;
    let revision = model.split(['@', ':']).nth(1)?;
    Some(left_of(&folder, revision, hash, size))
}

fn left_of(folder: &Path, revision: &str, hash: &str, size: u64) -> u64 {
    let blobs = folder.join("blobs");
    // Where Windows refuses links, which it does unless it is in developer
    // mode, the whole file is moved to the folder of its revision.
    let moved = std::fs::read_dir(folder.join("snapshots").join(revision))
        .into_iter()
        .flatten()
        .flatten()
        .any(|file| length(file.path()) == Some(size));
    if moved || blobs.join(hash).exists() {
        return 0;
    }
    let part = length(blobs.join(format!("{hash}.incomplete"))).unwrap_or(0);
    size.saturating_sub(part)
}

fn short_by(left: u64, free: u64) -> Option<u64> {
    let missing = (left + SPARE).saturating_sub(free);
    (left > 0 && missing > 0).then(|| missing.div_ceil(1_000_000_000))
}

/// Whether Hugging Face answers, whatever it says. An antivirus that reads
/// encrypted traffic answers in its place with a certificate of its own. The
/// engine trusts it, as Windows does. This client only knows the public ones.
pub fn reachable() -> bool {
    let host = std::env::var("HF_ENDPOINT").unwrap_or_default();
    let host = match host.trim_end_matches('/') {
        "" => "https://huggingface.co",
        host => host,
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .try_proxy_from_env(true)
        .build();
    match agent.head(&format!("{host}/robots.txt")).call() {
        Err(ureq::Error::Transport(e)) => refused_an_answer(&e),
        _ => true,
    }
}

/// Whether there was an answer, but not one that rustls accepts.
fn refused_an_answer(e: &ureq::Transport) -> bool {
    use std::io::{Error, ErrorKind};
    std::error::Error::source(e)
        .and_then(|e| e.downcast_ref::<Error>())
        .is_some_and(|e| e.kind() == ErrorKind::InvalidData)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_folder_must_be_here_and_take_large_files() {
        let here = tempfile::tempdir().unwrap();
        can_keep_in(here.path()).unwrap();
        assert_eq!(std::fs::read_dir(here.path()).unwrap().count(), 0);
        let gone = can_keep_in(&here.path().join("gone")).unwrap_err();
        assert!(gone.contains("can't write"), "{gone}");
        assert!(drive_fits(false, "NTFS").is_ok() && drive_fits(false, "exFAT").is_ok());
        assert!(drive_fits(false, "FAT32").unwrap_err().contains("4 GB"));
        assert!(drive_fits(true, "NTFS").unwrap_err().contains("network"));
    }
    use crate::model_selection::{GEMMA, SMALL};

    #[test]
    fn models_are_looked_for_where_the_engine_puts_them() {
        let only = |name: &'static str| {
            hub(
                move |asked| (asked == name).then(|| "set".into()),
                Some("cache".into()),
            )
            .unwrap()
        };
        assert_eq!(only("HF_HUB_CACHE"), PathBuf::from("set"));
        assert_eq!(only("HUGGINGFACE_HUB_CACHE"), PathBuf::from("set"));
        assert_eq!(only("HF_HOME"), PathBuf::from("set").join("hub"));
        let under = |root: &str| PathBuf::from(root).join("huggingface").join("hub");
        assert_eq!(only("XDG_CACHE_HOME"), under("set"));
        assert_eq!(only("SOMETHING_ELSE"), under("cache"));
        assert_eq!(hub(|_| Some("".into()), None), None);
    }

    #[test]
    fn a_download_is_followed_until_the_file_is_whole() {
        let hub = tempfile::tempdir().unwrap();
        let progress = |model| progress_in(hub.path(), model);
        assert_eq!(progress(SMALL), None, "nothing there yet");
        let blobs = hub.path().join("models--unsloth--Qwen3.5-4B-GGUF/blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        // A companion file of the same model is not the model.
        std::fs::write(blobs.join("0a27.incomplete"), "x").unwrap();
        assert_eq!(progress(SMALL), None);
        let hash = "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4";
        let part = blobs.join(format!("{hash}.incomplete"));
        std::fs::write(&part, "x").unwrap();
        assert_eq!(progress(SMALL).as_deref(), Some("0% of 2.7 GB"));
        assert_eq!(progress(GEMMA), None);
        assert_eq!(coming_in_to(hub.path()), 2);
        std::fs::write(&part, "more").unwrap();
        assert_eq!(coming_in_to(hub.path()), 5, "less than 1% also counts");
        std::fs::rename(&part, blobs.join(hash)).unwrap();
        assert_eq!(progress(SMALL), None);
        assert_eq!(coming_in_to(hub.path()), 1);
        assert_eq!(progress("someone/else@1:Q4"), None);
    }

    #[test]
    fn an_answer_that_is_not_trusted_is_an_answer() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", server.local_addr().unwrap());
        let call = || match ureq::head(&url).call() {
            Err(ureq::Error::Transport(e)) => refused_an_answer(&e),
            other => panic!("{other:?}"),
        };
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let (mut client, _) = server.accept().unwrap();
                let _ = client.read(&mut [0; 1024]);
                let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            });
            assert!(call());
        });
        drop(server);
        assert!(!call(), "nobody there");
    }

    #[test]
    fn only_what_is_left_to_download_needs_room() {
        const GB: u64 = 1_000_000_000;
        assert_eq!(short_by(3 * GB, 5 * GB), None);
        assert_eq!(short_by(3 * GB, 5 * GB - 1), Some(1));
        assert_eq!(short_by(3 * GB, 0), Some(5));
        assert_eq!(short_by(0, 0), None, "it is here");

        let hub = tempfile::tempdir().unwrap();
        let size = file_of(hub.path(), SMALL).unwrap().2;
        assert_eq!(left_in(hub.path(), SMALL), Some(size));
        assert_eq!(left_in(hub.path(), "someone/else@1:Q4"), None);

        let left = || left_of(hub.path(), "e87f", "00fe", 10);
        let blobs = hub.path().join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join("00fe.incomplete"), "four").unwrap();
        assert_eq!(left(), 6);
        std::fs::write(blobs.join("00fe"), "0123456789").unwrap();
        assert_eq!(left(), 0);

        // As on a PC that is not in developer mode.
        std::fs::remove_dir_all(&blobs).unwrap();
        let revision = hub.path().join("snapshots").join("e87f");
        std::fs::create_dir_all(&revision).unwrap();
        std::fs::write(revision.join("config.json"), "{}").unwrap();
        assert_eq!(left(), 10);
        std::fs::write(revision.join("model.gguf"), "0123456789").unwrap();
        assert_eq!(left(), 0);
    }

    #[test]
    fn every_model_on_offer_has_a_file_to_follow() {
        for rung in crate::app_config::LADDER {
            let (hash, size) = rung.file;
            assert!(hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
            assert!(size > 1_000_000_000, "{}", rung.label);
        }
    }
}
