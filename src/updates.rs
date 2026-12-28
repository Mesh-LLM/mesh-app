//! Says when a newer Mesh can be downloaded: nothing updates the app by itself.
//!
//! A published Windows build asks GitHub for the public list of releases a few
//! minutes after it starts, then once a day. Nothing is downloaded, and nothing
//! about this computer or its Mesh is sent. `MESH_LLM_NO_UPDATE_CHECK=1` turns
//! it off here as it does in the engine.
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The build a release made; `None` for one made by hand, which never asks.
const BUILD: Option<&str> = option_env!("MESH_APP_VERSION");
const RELEASES: &str = "https://api.github.com/repos/Mesh-LLM/mesh-app/releases";
const PAGES: &str = "https://github.com/Mesh-LLM/mesh-app/releases/";

const FIRST: Duration = Duration::from_secs(3 * 60);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const AFTER_A_FAILURE: Duration = Duration::from_secs(60 * 60);

/// The page of the newer release, once there is one.
#[derive(Clone, Default)]
pub struct Newer(Arc<Mutex<Option<String>>>);

impl Newer {
    pub fn page(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub fn watch() -> Newer {
    let newer = Newer::default();
    let declined = std::env::var_os("MESH_LLM_NO_UPDATE_CHECK").is_some_and(|v| v != "0");
    let Some(build) = BUILD.filter(|_| cfg!(windows) && !declined) else {
        return newer;
    };
    let found = newer.clone();
    std::thread::spawn(move || {
        std::thread::sleep(FIRST);
        loop {
            std::thread::sleep(match look(build) {
                Ok(page) => {
                    *found.0.lock().unwrap_or_else(PoisonError::into_inner) = page;
                    EVERY
                }
                Err(_) => AFTER_A_FAILURE,
            });
        }
    });
    newer
}

/// A build that is not among the releases, such as one from a test run, has no
/// date to compare: that is an error too, and is asked again.
fn look(build: &str) -> Result<Option<String>, String> {
    let own = get(&format!("{RELEASES}/tags/{}", tag(build)))?;
    let own = own["published_at"].as_str().ok_or("no date")?;
    Ok(newest(&get(&format!("{RELEASES}?per_page=30"))?, own))
}

fn get(url: &str) -> Result<Value, String> {
    let reply = crate::https::agent()
        .build()
        .get(url)
        .set("User-Agent", "Mesh")
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .call()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&reply.into_string().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

/// The tag the release workflows give `build`.
fn tag(build: &str) -> String {
    let prefix = if build.contains("-dev.") {
        "build-"
    } else {
        "v"
    };
    format!("{prefix}{build}")
}

/// The page of the newest release for this system published after `own`. Most
/// releases only have the macOS files, or get the Windows ones later.
fn newest(releases: &Value, own: &str) -> Option<String> {
    releases
        .as_array()?
        .iter()
        .filter(|release| release["draft"] == false && release["prerelease"] == false)
        .filter(|release| {
            release["assets"].as_array().is_some_and(|files| {
                files
                    .iter()
                    .filter_map(|file| file["name"].as_str())
                    .any(|name| name.contains("-windows-x64-") && name.ends_with("setup.exe"))
            })
        })
        // Both dates are UTC and written the same way, so they sort as text.
        .filter_map(|release| {
            Some((
                release["published_at"].as_str()?,
                release["html_url"].as_str()?,
            ))
        })
        .filter(|(published, page)| *published > own && page.starts_with(PAGES))
        .max()
        .map(|(_, page)| page.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(day: u8, files: &[&str]) -> Value {
        serde_json::json!({
            "draft": false,
            "prerelease": false,
            "published_at": format!("2027-01-{day:02}T03:20:00Z"),
            "html_url": format!("{PAGES}tag/day-{day}"),
            "assets": files.iter().map(|name| serde_json::json!({"name": name})).collect::<Vec<_>>(),
        })
    }

    const OWN: &str = "2027-01-10T03:20:00Z";
    const SETUP: &str = "Mesh-0.1.0-dev.abc-windows-x64-UNSIGNED-setup.exe";

    #[test]
    fn a_newer_release_counts_only_with_a_file_for_this_system() {
        let mac = release(12, &["Mesh-0.1.0-dev.abc-macos-arm64.dmg"]);
        let sum = release(13, &[&format!("{SETUP}.sha256")]);
        assert_eq!(newest(&serde_json::json!([mac, sum]), OWN), None);
        let signed = release(14, &["Mesh-0.1.0-windows-x64-setup.exe"]);
        assert!(newest(&serde_json::json!([signed]), OWN).is_some());
    }

    #[test]
    fn the_newest_one_is_shown_and_never_this_one_or_an_older_one() {
        let of = |days: &[u8]| {
            let list: Vec<_> = days.iter().map(|day| release(*day, &[SETUP])).collect();
            newest(&Value::from(list), OWN)
        };
        assert_eq!(of(&[8, 10]), None);
        assert_eq!(of(&[11, 14, 12, 10]), Some(format!("{PAGES}tag/day-14")));
        assert_eq!(
            newest(&serde_json::json!({"message": "rate limit"}), OWN),
            None
        );
    }

    #[test]
    fn drafts_early_builds_and_other_sites_are_left_out() {
        for (field, value) in [
            ("draft", Value::from(true)),
            ("prerelease", Value::from(true)),
            ("published_at", Value::Null),
            ("html_url", Value::from("https://example.com/setup.exe")),
        ] {
            let mut release = release(12, &[SETUP]);
            release[field] = value;
            assert_eq!(newest(&serde_json::json!([release]), OWN), None, "{field}");
        }
    }

    #[test]
    fn the_tag_is_the_one_the_workflows_use() {
        assert_eq!(tag("0.1.0-dev.26047d1f2"), "build-0.1.0-dev.26047d1f2");
        assert_eq!(tag("0.2.0"), "v0.2.0");
    }
}
