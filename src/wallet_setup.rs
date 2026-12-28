//! The wallet is a detail: when someone first chooses to pay or get paid, the
//! app installs the pinned `pay-lightning` payments plugin and Lexe wallet
//! plugin for them. Never at launch. Each archive is downloaded from its
//! GitHub release and must match the SHA-256 pinned here before anything is
//! extracted.
use mesh_llm_sdk::plugin_install::install::{install_plugin_archive, PluginInstallOptions};
use mesh_llm_sdk::plugin_install::store::PluginStore;
use mesh_llm_sdk::plugin_install::PluginProgressEvent;
use sha2::{Digest, Sha256};
use std::io::Read;

pub const NAME: &str = "lexe-wallet";
pub const VERSION: &str = "0.1.0";
const REPO: &str = "Mesh-LLM/lexe-wallet-plugin";
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;

/// `(target triple, SHA-256 of lexe-wallet v0.1.0's release archive)`.
const PINS: &[(&str, &str)] = &[
    (
        "aarch64-apple-darwin",
        "acd692e7b6cfa03ff51ee782bec8b9eec641f791ba9fdb65a81ac8080ce6433f",
    ),
    (
        "x86_64-apple-darwin",
        "cc95edd3a8440464847f7132b14ec869e831de97ca3a05fb8d61c227b267861b",
    ),
    (
        "aarch64-pc-windows-msvc",
        "b224f071c3304563fa4c09c41589e7ec95220a91fd59d4c3927e0e75a0536a46",
    ),
    (
        "x86_64-pc-windows-msvc",
        "43468986ac75f93e82520c31cb17b110583dd6724047d7ed12e175918729b540",
    ),
    (
        "aarch64-unknown-linux-gnu",
        "c2a612e1cf6c7823a2c5fcfcfe1af363a3a66e548a79f92a2a5aa3de25e97baf",
    ),
    (
        "x86_64-unknown-linux-gnu",
        "e565454cd5b8c8daf7e3091c1bffb9a30b205156c2a69cbe8c2c6f8f13589d64",
    ),
];

/// The node is payment-agnostic: payments are the `pay-lightning` plugin,
/// which reaches the wallet plugin through its `wallet.v1` binding.
const PAYMENTS: Plugin = Plugin {
    name: crate::payments::PLUGIN,
    version: "0.1.2",
    repo: "Mesh-LLM/ln-payments-plugin",
    pins: &[
        (
            "aarch64-apple-darwin",
            "8a2fee08a46529a090ab5b00af62ef2fd00b2147efc05cd709eb5ff3b644e10f",
        ),
        (
            "x86_64-pc-windows-msvc",
            "804b9b4213e8afeb6b2c11ead6e3fac321ca40b009b4ba662fe0e848be7598f7",
        ),
        (
            "aarch64-unknown-linux-gnu",
            "1eeed1828a7d208c876a262ecd0231e69a8b68fdb4fe7a32d949e1e17c507c18",
        ),
        (
            "x86_64-unknown-linux-gnu",
            "cefa1f1155e4d9a503f92d031e245168971fb98eed349ae9be8f7dd55560fb65",
        ),
    ],
};

const WALLET: Plugin = Plugin {
    name: NAME,
    version: VERSION,
    repo: REPO,
    pins: PINS,
};

struct Plugin {
    name: &'static str,
    version: &'static str,
    repo: &'static str,
    pins: &'static [(&'static str, &'static str)],
}

impl Plugin {
    fn pin(&self, triple: &str) -> Option<&'static str> {
        self.pins
            .iter()
            .find(|(t, _)| *t == triple)
            .map(|(_, s)| *s)
    }

    fn archive_name(&self, triple: &str) -> String {
        let ext = if triple.contains("windows") {
            "zip"
        } else {
            "tar.gz"
        };
        format!("{}-v{}-{triple}.{ext}", self.name, self.version)
    }

    fn archive_url(&self, triple: &str) -> String {
        format!(
            "https://github.com/{}/releases/download/v{}/{}",
            self.repo,
            self.version,
            self.archive_name(triple)
        )
    }

    /// Any installed version counts: the operator may have installed one by hand.
    fn installed(&self, store: &PluginStore) -> bool {
        store.try_load(self.name).ok().flatten().is_some()
    }
}

/// Both the payments plugin and the wallet it pays through are installed.
pub fn installed() -> bool {
    PluginInstallOptions::from_env()
        .ok()
        .map(|o| PluginStore::new(o.store_root))
        .is_some_and(|store| [PAYMENTS, WALLET].iter().all(|p| p.installed(&store)))
}

fn verify(bytes: &[u8], expected: &str) -> Result<(), String> {
    let actual = hex(&Sha256::digest(bytes));
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "wallet download did not match its pinned checksum ({actual}); nothing installed"
        ))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Blocking: download, verify, install whatever is missing into the shared
/// plugin store.
pub fn install() -> Result<(), String> {
    let options = PluginInstallOptions::from_env().map_err(|e| format!("{e:#}"))?;
    let store = PluginStore::new(options.store_root.clone());
    for plugin in [WALLET, PAYMENTS] {
        if !plugin.installed(&store) {
            install_one(&plugin, &options)?;
        }
    }
    Ok(())
}

fn install_one(plugin: &Plugin, options: &PluginInstallOptions) -> Result<(), String> {
    let triple = options.target.triple().to_string();
    let expected = plugin
        .pin(&triple)
        .ok_or_else(|| format!("no {} build for {triple}", plugin.name))?;
    let response = crate::https::agent()
        .build()
        .get(&plugin.archive_url(&triple))
        .timeout(std::time::Duration::from_secs(300))
        .call()
        .map_err(|e| format!("could not download {}: {e}", plugin.name))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_ARCHIVE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("could not download {}: {e}", plugin.name))?;
    if bytes.len() as u64 > MAX_ARCHIVE {
        return Err(format!(
            "{} download is too large; nothing installed",
            plugin.name
        ));
    }
    verify(&bytes, expected)?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = dir.path().join(plugin.archive_name(&triple));
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    install_plugin_archive(
        plugin.name,
        plugin.version,
        &path,
        options,
        &mut |_: PluginProgressEvent| {},
    )
    .map_err(|e| format!("could not install {}: {e:#}", plugin.name))?;
    Ok(())
}

/// Earlier tray builds ran Lexe as the built-in `wallet-lexe` plugin with its
/// data in `payments/lexe/`. The installed `lexe-wallet` plugin keeps its data
/// in `payments/wallets/lexe-wallet/`. Copy (never move) the old wallet there
/// and re-point the ledger pin, so the funded wallet opens instead of a new,
/// empty one. Does nothing once migrated or when there is no old wallet.
pub fn migrate_builtin_wallet(profile: &std::path::Path) -> Result<bool, String> {
    let payments = profile.join("payments");
    let old = payments.join("lexe");
    let new = payments.join("wallets").join(NAME);
    if !old.join("seedphrase.txt").is_file() || new.join("seedphrase.txt").exists() {
        return Ok(false);
    }
    let status = std::process::Command::new("/bin/cp")
        .arg("-Rp")
        .arg(&old)
        .arg(&new)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!(
            "could not copy {} to {}",
            old.display(),
            new.display()
        ));
    }
    let pin = payments.join("wallet-provider.json");
    if let Ok(text) = std::fs::read_to_string(&pin) {
        let mut value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if value["plugin"] == "wallet-lexe" {
            value["plugin"] = NAME.into();
            std::fs::write(&pin, serde_json::to_vec_pretty(&value).unwrap())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    // The built-in wallet only ever shipped in the Mac app.
    #[cfg(unix)]
    #[test]
    fn migrates_builtin_lexe_wallet_once_by_copy() {
        let profile = tempfile::tempdir().unwrap();
        let p = profile.path().join("payments");
        std::fs::create_dir_all(p.join("lexe/prod-mainnet-sgx")).unwrap();
        std::fs::write(p.join("lexe/seedphrase.txt"), "seed").unwrap();
        std::fs::write(
            p.join("wallet-provider.json"),
            r#"{"plugin":"wallet-lexe","wallet_id":"w"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(p.join("wallets")).unwrap();
        assert!(super::migrate_builtin_wallet(profile.path()).unwrap());
        let new = p.join("wallets/lexe-wallet");
        assert_eq!(
            std::fs::read_to_string(new.join("seedphrase.txt")).unwrap(),
            "seed"
        );
        assert!(p.join("lexe/seedphrase.txt").exists(), "original kept");
        let pin: serde_json::Value =
            serde_json::from_slice(&std::fs::read(p.join("wallet-provider.json")).unwrap())
                .unwrap();
        assert_eq!(pin["plugin"], super::NAME);
        assert_eq!(pin["wallet_id"], "w");
        assert!(
            !super::migrate_builtin_wallet(profile.path()).unwrap(),
            "once"
        );
    }

    use super::*;

    #[test]
    fn every_supported_target_is_pinned_to_a_sha256() {
        for plugin in [PAYMENTS, WALLET] {
            for (triple, sha) in plugin.pins {
                assert_eq!(sha.len(), 64, "{triple}");
                assert!(sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            }
            assert!(plugin.pin("aarch64-apple-darwin").is_some());
            assert!(plugin.pin("riscv64-unknown-linux-gnu").is_none());
        }
    }

    #[test]
    fn release_urls_match_the_published_asset_names() {
        assert_eq!(
            WALLET.archive_url("aarch64-apple-darwin"),
            "https://github.com/Mesh-LLM/lexe-wallet-plugin/releases/download/v0.1.0/lexe-wallet-v0.1.0-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(
            PAYMENTS.archive_url("aarch64-apple-darwin"),
            "https://github.com/Mesh-LLM/ln-payments-plugin/releases/download/v0.1.2/pay-lightning-v0.1.2-aarch64-apple-darwin.tar.gz"
        );
        assert!(WALLET
            .archive_name("x86_64-pc-windows-msvc")
            .ends_with(".zip"));
    }

    #[test]
    fn a_tampered_archive_is_refused() {
        let good = hex(&Sha256::digest(b"archive"));
        assert!(verify(b"archive", &good).is_ok());
        assert!(verify(b"tampered", &good).is_err());
    }

    /// Real download + checksum + install into a throwaway store.
    /// `cargo test --lib wallet_setup -- --ignored`
    #[test]
    #[ignore]
    fn live_install_into_a_temp_store() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("MESH_LLM_PLUGIN_DIR", dir.path());
        assert!(!installed());
        install().unwrap();
        assert!(installed());
    }
}
