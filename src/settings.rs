//! Launcher-owned preferences, not a second Mesh configuration model.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The node version floor Private declares when it creates a Mesh.
///
/// This is the one requirement the tray sets, and it is not really about
/// versions: a Mesh created with *any* requirement is requirement-aware, which
/// is what makes its invite a signed 24-hour bearer token that only the
/// originator can mint (`mesh-llm-host-runtime/src/mesh/node_identity.rs:106-185`).
/// Without a requirement the Mesh is unrestricted and the invite degrades to an
/// unsigned address token with no expiry.
///
/// It is a deliberate constant, not the bundled version, because the Mesh ID is
/// the hash of the policy: changing this value creates a *different* Mesh, and
/// the engine refuses to start Private against a genesis policy whose
/// requirements no longer match the flags
/// (`mesh/node_requirements.rs:129-135`). So bumping it means everybody
/// re-pastes a new invite, and that has to be a decision rather than a
/// side-effect of shipping a new runtime.
pub const MIN_NODE_VERSION: &str = "0.76.0";

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Connection {
    #[default]
    Automatic,
    Private {
        invite: Option<String>,
    },
}

/// Current launcher settings: one selected private invite, not a seed history.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub share_compute: bool,
    pub connection: Connection,
    pub console_port: u16,
    pub api_port: u16,
    /// Conditions that pause sharing (hours, busy machine); see share_rules.
    pub share_rules: crate::share_rules::ShareRules,
    /// Most memory a shared model may be planned for, in GB; `None` = automatic.
    pub memory_limit_gb: Option<u16>,
    /// Let other mesh members see this computer's name and GPU.
    pub show_host: bool,
    /// Where models are kept; `None` = the engine's usual folder.
    pub models_folder: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            connection: Connection::Automatic,
            share_compute: true,
            console_port: 3232,
            api_port: 9447,
            share_rules: Default::default(),
            memory_limit_gb: None,
            show_host: true,
            models_folder: None,
        }
    }
}

impl Settings {
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join("launcher.json");
        let settings: Self = match crate::app_config::read_patiently(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| {
                format!(
                    "Cannot read {}: {e}. Existing choice left unchanged.",
                    path.display()
                )
            })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(format!("Cannot read {}: {e}", path.display())),
        };
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.console_port == 0 || self.api_port == 0 || self.console_port == self.api_port {
            return Err("Mesh needs two different, nonzero ports".into());
        }
        if let Connection::Private {
            invite: Some(invite),
        } = &self.connection
        {
            validate_invite(invite)?;
        }
        Ok(())
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        use std::io::Write;
        self.validate()?;
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
        file.write_all(&serde_json::to_vec(self).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        // The engine has already stopped for this change: a backup or an
        // antivirus that holds the file for a moment must not leave Mesh off.
        let mut file = Some(file.into_temp_path());
        crate::app_config::patiently(|| {
            let held = file.take().expect("back after each refusal");
            held.persist(root.join("launcher.json")).map_err(|e| {
                file = Some(e.path);
                e.error
            })
        })
        .map_err(|e| e.to_string())
    }

    /// Select this private mesh, replacing all previously saved invites.
    pub fn accept_seed(&mut self, seed: &str) -> Result<(), String> {
        validate_invite(seed)?;
        let next = Self {
            connection: Connection::Private {
                invite: Some(seed.into()),
            },
            ..self.clone()
        };
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// The single invite for the selected private Mesh.
    pub fn joins(&self) -> Vec<&String> {
        match &self.connection {
            Connection::Private { invite } => invite.iter().collect(),
            Connection::Automatic => Vec::new(),
        }
    }
}

pub fn home() -> Result<PathBuf, String> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .ok_or_else(|| "Cannot locate your home directory".into())
}

/// Launcher-owned state: `launcher.json` and the logs, and nothing else.
pub fn data_root() -> Result<PathBuf, String> {
    Ok(home()?.join(".mesh-app"))
}

/// The one Mesh profile on this machine. The tray runs the engine as the user,
/// against the same `~/.mesh-llm` the plain CLI and Buzz use, so there is one
/// node identity per machine however Mesh is started.
pub fn mesh_profile() -> Result<PathBuf, String> {
    Ok(home()?.join(".mesh-llm"))
}

pub fn validate_invite(invite: &str) -> Result<(), String> {
    if invite.is_empty()
        || invite.len() > 32 * 1024
        || !invite
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("Paste the complete Mesh invite, without spaces or a command.".into());
    }
    Ok(())
}

/// The invite in `pasted`. Chat programs break long lines, and people copy the
/// quotes around it: an invite has neither, so both go. One that lost its end no
/// longer reads as an invite. The engine would run alone with it, and say so in
/// its log only.
pub fn read_invite(pasted: &str) -> Result<String, String> {
    let invite: String = pasted
        .chars()
        .filter(|c| !c.is_whitespace() && !"\"'`“”‘’«»<>\u{200b}\u{feff}".contains(*c))
        .collect();
    if validate_invite(&invite).is_err() || content(&invite).is_none() {
        return Err(
            "This is not a complete Mesh invite. Copy all of the invite you were sent, and nothing else, then try again."
                .into(),
        );
    }
    Ok(invite)
}

/// The Mesh that `invite` leads to.
pub fn invited_to(invite: &str) -> Option<String> {
    Some(content(invite)?["mesh_id"].as_str()?.to_owned())
}

fn content(invite: &str) -> Option<serde_json::Value> {
    serde_json::from_slice(&base64url(invite)?)
        .ok()
        .filter(serde_json::Value::is_object)
}

/// Whether `invite` says that its time is over. The engine then only uses it on a
/// computer that joined with it before. Elsewhere it runs alone, and says so in
/// its log only.
pub fn expired(invite: &str, now_ms: u64) -> bool {
    content(invite)
        .and_then(|invite| invite["expires_at_unix_ms"].as_u64())
        .is_some_and(|end| end <= now_ms)
}

fn base64url(text: &str) -> Option<Vec<u8>> {
    let (mut bytes, mut bits, mut held) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        bits = (bits << 6 | u32::from(value)) & 0xFFFF;
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    Some(bytes)
}

/// Whether pasted text is worth prefilling a join field with. A signed invite is
/// a long base64url token — around 2,200 characters — so this is deliberately
/// not the same thing as valid: a short word from the clipboard is not an
/// invite, and putting it in the field would look like Mesh had found one.
pub fn looks_like_invite(text: &str) -> bool {
    let text = text.trim();
    text.len() > 256 && validate_invite(text).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_past_its_time_is_known_before_joining() {
        // {"version":1,"expires_at_unix_ms":1798445120839,"mesh_id":"~~~???"}
        let invite = "eyJ2ZXJzaW9uIjoxLCJleHBpcmVzX2F0X3VuaXhfbXMiOjE3OTg0NDUxMjA4MzksIm1lc2hfaWQiOiJ-fn4_Pz8ifQ";
        assert!(!expired(invite, 1_798_445_120_838));
        assert!(expired(invite, 1_798_445_120_839));
        // Not for this app to judge: the engine reads it.
        assert!(!expired("their-invite", u64::MAX));
        assert!(!expired("e30", u64::MAX));
    }

    #[test]
    fn an_invite_is_read_through_what_a_chat_does_to_it() {
        // {"version":1,"expires_at_unix_ms":1798445120839,"mesh_id":"~~~???"}
        let invite = "eyJ2ZXJzaW9uIjoxLCJleHBpcmVzX2F0X3VuaXhfbXMiOjE3OTg0NDUxMjA4MzksIm1lc2hfaWQiOiJ-fn4_Pz8ifQ";
        let (start, end) = invite.split_at(40);
        for pasted in [
            invite.to_string(),
            format!("  {invite}\r\n"),
            format!("{start}\r\n{end}"),
            format!("“{invite}”"),
            format!("`{start} {end}`"),
        ] {
            assert_eq!(read_invite(&pasted).unwrap(), invite, "{pasted}");
        }
        assert_eq!(invited_to(invite).as_deref(), Some("~~~???"));
        // Cut short, a word that was on the clipboard, or a whole command.
        for wrong in [
            start,
            &invite[..invite.len() - 4],
            "",
            "hello",
            "1234",
            "e30x",
        ] {
            assert!(read_invite(wrong).is_err(), "{wrong}");
        }
        assert!(read_invite(&format!("mesh-llm --join {invite}")).is_err());
    }

    #[test]
    fn compute_defaults_on_and_off_survives_join_and_restart() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(settings.share_compute);
        settings.share_compute = false;
        settings.accept_seed("invite").unwrap();
        let root = tempfile::tempdir().unwrap();
        settings.save(root.path()).unwrap();
        assert!(!Settings::load(root.path()).unwrap().share_compute);
    }

    /// Mesh would stay off after a sign-in otherwise, when antivirus programs
    /// read everything.
    #[cfg(windows)]
    #[test]
    fn a_file_that_is_held_for_a_moment_does_not_keep_mesh_off() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let settings = Settings {
            share_compute: false,
            ..Default::default()
        };
        settings.save(root.path()).unwrap();
        let hold = || {
            let alone = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(root.path().join("launcher.json"))
                .unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                drop(alone);
            })
        };
        let antivirus = hold();
        assert!(!Settings::load(root.path()).unwrap().share_compute);
        antivirus.join().unwrap();

        let antivirus = hold();
        Settings::default().save(root.path()).unwrap();
        antivirus.join().unwrap();
        assert!(Settings::load(root.path()).unwrap().share_compute);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn removed_seeds_are_neither_joined_nor_saved() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("launcher.json"),
            r#"{"connection":{"mode":"private","invite":"current"},"seeds":["discarded"]}"#,
        )
        .unwrap();
        let settings = Settings::load(root.path()).unwrap();
        assert_eq!(settings.joins(), vec![&"current".to_string()]);
        settings.save(root.path()).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join("launcher.json")).unwrap())
                .unwrap();
        assert!(saved.get("seeds").is_none());
    }

    #[test]
    fn joining_replaces_old_invites_and_survives_restart() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings {
            connection: Connection::Private {
                invite: Some("original".into()),
            },
            share_compute: false,
            console_port: 4242,
            api_port: 4243,
            share_rules: Default::default(),
            memory_limit_gb: None,
            show_host: true,
            models_folder: Some("models".into()),
        };
        settings.accept_seed("new-mesh").unwrap();
        settings.save(root.path()).unwrap();
        let settings = Settings::load(root.path()).unwrap();
        assert_eq!(settings.models_folder, Some("models".into()));
        assert_eq!((settings.console_port, settings.api_port), (4242, 4243));
        assert_eq!(settings.joins(), vec![&"new-mesh".to_string()]);
    }

    #[test]
    fn joining_from_public_selects_only_the_supplied_invite() {
        let mut settings = Settings::default();
        settings.accept_seed("new-mesh").unwrap();
        settings.accept_seed("new-mesh").unwrap();
        assert_eq!(
            settings.connection,
            Connection::Private {
                invite: Some("new-mesh".into()),
            }
        );
        assert_eq!(settings.joins(), vec![&"new-mesh".to_string()]);
    }

    #[test]
    fn invalid_join_preserves_the_existing_selection() {
        let mut settings = Settings {
            connection: Connection::Private {
                invite: Some("original".into()),
            },
            ..Default::default()
        };
        let before = serde_json::to_value(&settings).unwrap();
        assert!(settings.accept_seed("").is_err());
        assert_eq!(serde_json::to_value(&settings).unwrap(), before);
    }

    #[test]
    fn the_machine_keeps_one_identity_in_both_modes() {
        // Switching Public/Private must not change which node you are: the
        // profile is the user's, and mode is only a set of flags.
        assert_eq!(mesh_profile().unwrap(), home().unwrap().join(".mesh-llm"));
        assert_eq!(data_root().unwrap(), home().unwrap().join(".mesh-app"));
        assert_ne!(mesh_profile().unwrap(), data_root().unwrap());
    }

    /// The version floor is not a version preference: it is what makes the Mesh
    /// requirement-aware, so only the node that *creates* the Mesh may declare
    /// it. A joiner that also declared it would be describing a second Mesh.

    #[test]
    fn saves_and_reloads_private_connection() {
        let root = tempfile::tempdir().unwrap();
        let settings = Settings {
            connection: Connection::Private {
                invite: Some("saved-invite".into()),
            },
            ..Default::default()
        };
        settings.save(root.path()).unwrap();
        let loaded = Settings::load(root.path()).unwrap();
        assert_eq!(loaded.connection, settings.connection);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(root.path().join("launcher.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
        }
    }
    #[test]
    fn rejects_invite_commands_and_urls() {
        for value in [
            "",
            "mesh-llm --join token",
            "https://example.com",
            "token\n",
        ] {
            assert!(validate_invite(value).is_err());
        }
        validate_invite("A-token_of-the_right-shape").unwrap();
    }
    #[test]
    fn only_a_token_sized_clipboard_prefills_the_join_field() {
        assert!(!looks_like_invite(""));
        assert!(!looks_like_invite("join my mesh"));
        assert!(!looks_like_invite(&"a".repeat(256)));
        assert!(looks_like_invite(&format!("  {}  ", "a".repeat(2187))));
        // Long, but not an invite: spaces and punctuation are not base64url.
        assert!(!looks_like_invite(&"word ".repeat(200)));
    }

    /// Mutual trust is the whole point of the pivot: a Private node must never
    /// launch with a per-person allowlist, in either the creating or the
    /// joining shape.

    #[test]
    fn a_launcher_file_from_the_allowlist_tray_still_opens_and_forgets_its_grants() {
        // The old fields describe a membership model that no longer exists.
        // Opening must succeed; the grants must not come back in any form.
        let settings: Settings = serde_json::from_str(
            r#"{"connection":{"mode":"private","invite":"old-invite"},
                "admitted_owners":["abababababababababababababababababababababababababababababababab"],
                "owner_names":{"abababababababababababababababababababababababababababababababab":"Jo"},
                "exchange":{"generation":3},"replies":[],"membership_receipt":null,
                "issued_membership_invitations":["x"],"applied_membership_receipts":[]}"#,
        )
        .unwrap();
        settings.validate().unwrap();
        assert_eq!(settings.joins(), vec![&"old-invite".to_string()]);
        let written = serde_json::to_string(&settings).unwrap();
        assert!(!written.contains("admitted_owners"));
        assert!(!written.contains("exchange"));
    }
    #[test]
    fn malformed_saved_choice_is_not_reinterpreted_as_auto() {
        assert!(serde_json::from_str::<Settings>(r#"{"connection":{"mode":"typo"}}"#).is_err());
        let settings = Settings {
            connection: Connection::Private {
                invite: Some("".into()),
            },
            ..Settings::default()
        };
        assert!(settings.validate().is_err());
    }
    #[test]
    fn roundtrips_private_choice_and_checks_ports() {
        let mut settings = Settings {
            connection: Connection::Private {
                invite: Some("opaque".into()),
            },
            ..Settings::default()
        };
        let decoded: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(settings.connection, decoded.connection);
        settings.api_port = settings.console_port;
        assert!(settings.validate().is_err());
    }
}

/// Wallet, pricing and spending belong to the public mesh only. A private
/// mesh is owner-only and free; switching to it hides payments but never
/// touches wallet data.
pub fn payments_visible(connection: &Connection) -> bool {
    matches!(connection, Connection::Automatic)
}

#[cfg(test)]
mod payments_visibility_tests {
    use super::*;
    #[test]
    fn payments_are_public_only() {
        assert!(payments_visible(&Connection::Automatic));
        assert!(!payments_visible(&Connection::Private { invite: None }));
        assert!(!payments_visible(&Connection::Private {
            invite: Some("t".into())
        }));
    }
}
