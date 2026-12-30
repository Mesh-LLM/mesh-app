//! Mesh app preferences the panel edits: which ladder model to share, its
//! and price. Stored as `~/.mesh-app/mesh-app.toml`; the tray
//! reads it, picks the model and applies the price once the model is served.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct Price {
    pub input_sats: u64,
    pub output_sats: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct AppConfig {
    /// Ladder model to share; `None` = automatic hardware pick.
    pub model: Option<String>,
    /// Programs that never pause sharing, such as `["photoshop.exe"]`, for
    /// what the app takes for a game and is not. `mesh.log` names them.
    pub not_games: Vec<String>,
    /// Price per model, sats per 1M tokens. Absent = ladder suggestion;
    /// 0/0 = free.
    pub prices: BTreeMap<String, Price>,
}

pub const FREE: Price = Price {
    input_sats: 0,
    output_sats: 0,
};

pub struct Rung {
    pub label: &'static str,
    pub model: &'static str,
    /// SHA-256 and size of its file at that revision, to follow the download.
    pub file: (&'static str, u64),
    pub suggested: Price,
}

/// Same rungs as the automatic pick, largest first. Suggested prices are
/// sats per 1M tokens, from hosted prices at $82.3k/BTC (2026-10-19):
/// OpenRouter Qwen3.8-27B (kept for Inkling 2 Mini), SiliconFlow Gemma 4 12B, OpenRouter Qwen3.5-9B.
pub const LADDER: [Rung; 3] = [
    Rung {
        label: "Inkling 2 Mini",
        model: crate::model_selection::LARGE,
        file: (
            "e64276656f072e9b2197a61723667cbdb71da66a716ffd966e572c21088f3cd3",
            17_629_760_736,
        ),
        suggested: Price {
            input_sats: 250,
            output_sats: 2000,
        },
    },
    Rung {
        label: "Gemma 4 12B",
        model: crate::model_selection::GEMMA,
        file: (
            "0a270ec9fe6b34f4a0d33992b6135117b484ebc4766ab76b51d4ae8c457e4c42",
            7_121_861_440,
        ),
        suggested: Price {
            input_sats: 125,
            output_sats: 375,
        },
    },
    Rung {
        label: "Qwen3.5 4B",
        model: crate::model_selection::SMALL,
        file: (
            "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
            2_740_937_888,
        ),
        suggested: Price {
            input_sats: 100,
            output_sats: 150,
        },
    },
];

pub fn path(root: &Path) -> PathBuf {
    root.join("mesh-app.toml")
}

/// Windows refuses a file while another program, such as a backup, holds it:
/// that passes, and says nothing of what is in the file.
pub(crate) fn read_patiently(file: &Path) -> std::io::Result<String> {
    patiently(|| std::fs::read_to_string(file))
}

/// It refuses to have the file replaced as well.
pub(crate) fn patiently<T>(mut act: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    use std::io::ErrorKind::{InvalidData, NotFound};
    let mut tries = 20;
    loop {
        match act() {
            Err(e) if tries > 0 && !matches!(e.kind(), NotFound | InvalidData) => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

/// The next change writes this file: keep what was in it. One that may not be
/// read can still be moved.
fn keep_unreadable(root: &Path, why: &str) {
    let file = path(root);
    let kept = file.with_extension("toml.bad");
    let result = std::fs::copy(&file, &kept)
        .map(|_| ())
        .or_else(|_| std::fs::rename(&file, &kept));
    eprintln!(
        "{} is unreadable ({why}), kept as {}: {result:?}",
        file.display(),
        kept.display()
    );
}

impl AppConfig {
    pub fn load(root: &Path) -> Self {
        match Self::read(root) {
            Ok(config) => config.unwrap_or_default(),
            Err(e) => {
                keep_unreadable(root, &e);
                Self::default()
            }
        }
    }

    /// `None` without a file.
    pub fn read(root: &Path) -> Result<Option<Self>, String> {
        match read_patiently(&path(root)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            // Also text in another encoding, which some Windows editors write.
            Err(e) => Err(e.to_string()),
            Ok(text) => toml::from_str(&text).map(Some).map_err(|e| e.to_string()),
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let mut config = self.clone();
        // This list is written by hand, maybe since the app read it.
        match Self::read(root) {
            Ok(Some(theirs)) => config.not_games = theirs.not_games,
            Ok(None) => {}
            Err(e) => keep_unreadable(root, &e),
        }
        let text = toml::to_string(&config).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let tmp = path(root).with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        patiently(|| std::fs::rename(&tmp, path(root))).map_err(|e| e.to_string())
    }

    /// Price to serve `model` at: the saved one, else the ladder suggestion.
    /// A saved 0/0 means "free" (`None`).
    pub fn price_for(&self, model: &str) -> Option<Price> {
        let p = self.prices.get(model).copied().or_else(|| {
            LADDER
                .iter()
                .find(|r| r.model == model)
                .map(|r| r.suggested)
        })?;
        (p != FREE).then_some(p)
    }

    /// These preferences with every model free. Without a price of its own, a
    /// ladder model would get its suggested one.
    pub fn free_of_charge(&self) -> Self {
        Self {
            prices: LADDER.iter().map(|r| (r.model.into(), FREE)).collect(),
            ..self.clone()
        }
    }

    /// The chosen model, only if it is a ladder rung that fits this machine
    /// and the memory limit.
    pub fn chosen_model(&self, limit: Option<u16>) -> Option<&'static str> {
        let want = self.model.as_deref()?;
        LADDER
            .iter()
            .find(|r| r.model == want && crate::model_selection::fits(r.model, limit))
            .map(|r| r.model)
    }
}

/// Short display name for a model ref.
pub fn label(model: &str) -> &str {
    LADDER
        .iter()
        .find(|r| r.model == model)
        .map(|r| r.label)
        .unwrap_or(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_unreadable_file_is_kept_before_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(AppConfig::load(dir.path()).model, None);
        // Nothing to keep.
        let kept = dir.path().join("mesh-app.toml.bad");
        assert!(!kept.exists());
        // A line cut short, and the UTF-16 PowerShell writes.
        for text in [&b"model = "[..], &b"\xff\xfem\0o\0d\0e\0l\0"[..]] {
            std::fs::write(path(dir.path()), text).unwrap();
            AppConfig::load(dir.path()).save(dir.path()).unwrap();
            assert_eq!(std::fs::read(&kept).unwrap(), text);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_is_held_for_a_moment_is_not_a_bad_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let config = AppConfig {
            model: Some("chosen".into()),
            ..Default::default()
        };
        config.save(dir.path()).unwrap();
        let alone = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path(dir.path()))
            .unwrap();
        let backup = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(alone);
        });
        assert_eq!(AppConfig::load(dir.path()).model, config.model);
        backup.join().unwrap();
        assert!(!dir.path().join("mesh-app.toml.bad").exists());
    }

    #[test]
    fn round_trips_and_ignores_unknown_models() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig {
            model: Some("not-on-ladder".into()),
            not_games: vec!["photoshop.exe".into()],
            ..Default::default()
        };
        c.prices.insert(
            "m".into(),
            Price {
                input_sats: 1,
                output_sats: 2,
            },
        );
        c.save(dir.path()).unwrap();
        let back = AppConfig::load(dir.path());
        assert_eq!(back, c);
        // Added by hand while the app runs, which then saves a change.
        let mut theirs = c.clone();
        theirs.not_games.push("sharex.exe".into());
        std::fs::write(path(dir.path()), toml::to_string(&theirs).unwrap()).unwrap();
        c.save(dir.path()).unwrap();
        assert_eq!(AppConfig::load(dir.path()), theirs);
        assert_eq!(back.chosen_model(None), None);
        let rung = LADDER[0].model;
        assert_eq!(back.price_for(rung), Some(LADDER[0].suggested));
        let mut c = back;
        c.prices.insert(rung.into(), FREE);
        assert_eq!(c.price_for(rung), None);
    }
}
