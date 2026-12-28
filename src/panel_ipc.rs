//! Tray <-> panel: the panel drops one-line action files into
//! `panel-commands/`; the tray runs them as if clicked and publishes what the
//! panel shows in `panel-state.json`. Plain files keep both sides simple.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct State {
    pub status: String,
    pub api_port: u16,
    pub console_port: u16,
    pub memory_limit_gb: Option<u16>,
    /// Limits this machine can offer, smallest first.
    pub memory_choices: Vec<u16>,
    /// Where models are kept; `None` where that cannot be chosen.
    pub models_folder: Option<String>,
    /// The user chose it.
    pub models_folder_chosen: bool,
    pub show_host: bool,
    /// Mesh starts at sign-in; `None` where that is not offered.
    pub at_login: Option<bool>,
    pub goose_available: bool,
    pub pi_available: bool,
    pub rules: crate::share_rules::ShareRules,
    pub preferences: crate::app_config::AppConfig,
    pub automatic_model: Option<String>,
    pub available_models: Vec<String>,
    /// Last processed command, including a cancelled native confirmation.
    pub command_revision: u64,
    /// What is wrong with the engine.
    pub error: Option<String>,
    /// Why the last action did nothing, whether the engine runs or not.
    pub action_error: Option<String>,
    /// No engine runs, and `error` says why. `sharing` is what the user asked
    /// for, so it can be true here.
    pub stopped: bool,
    /// The engine is coming up and no change waits to be applied.
    pub starting: bool,
    pub sharing: bool,
    pub busy: bool,
    pub share_status: String,
    /// What keeps this computer's model from being shared, and what to do about
    /// it. `None` once it is, or when it has none.
    pub waiting: Option<String>,
    /// Name of the model being served, if any, whoever picked it.
    pub serving: Option<String>,
    /// Engine model id being served (for the agent setup prompt).
    pub model_id: Option<String>,
    pub public: bool,
    pub balance_sats: Option<u64>,
    pub wallet: bool,
    /// Engine-confirmed spending policy, never inferred from wallet balance.
    pub spending: Option<Spending>,
    pub spending_busy: bool,
    pub spending_error: Option<String>,
    /// USD cents per BTC for the "≈ $" hints; `None` until a rate is known.
    pub usd_per_btc_cents: Option<u64>,
    /// A newer Mesh can be downloaded.
    pub update: bool,
    /// Live inference counters for the Activity card.
    pub activity: Option<crate::status::Activity>,
    /// The tray's pid; the panel quits when it is gone.
    pub tray_pid: u32,
    /// The tray was asked to quit, and waits for its engine to stop.
    pub quitting: bool,
    /// Bumped by Settings while the panel is open: bring the window forward.
    pub raise: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Spending {
    pub enabled: bool,
    pub daily_limit_msat: Option<u64>,
    pub spent_msat: u64,
    pub remaining_msat: u64,
}

/// Typed preference changes share the same queue as native menu actions.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub enum Action {
    SetSpending {
        enabled: bool,
        daily_limit_sats: String,
    },
    SetModel(Option<String>),
    SetPrice {
        model: String,
        price: crate::app_config::Price,
    },
    SetMemoryLimit(Option<u16>),
    SetShowHost(bool),
    SetPorts {
        api: u16,
        console: u16,
    },
}

pub fn send_action(root: &Path, action: &Action) -> Result<(), String> {
    send(
        root,
        &serde_json::to_string(action).map_err(|e| e.to_string())?,
    )
}

/// Let the dialog the tray may answer a click with open in front. Windows keeps
/// that for the program that was clicked, and would leave it behind the panel.
#[cfg(windows)]
pub fn let_in_front(tray: u32) {
    // SAFETY: plain call; it only fails.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(tray) };
}

fn commands(root: &Path) -> PathBuf {
    root.join("panel-commands")
}

fn state_path(root: &Path) -> PathBuf {
    root.join("panel-state.json")
}

pub fn send(root: &Path, id: &str) -> Result<(), String> {
    let dir = commands(root);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{nanos}"));
    std::fs::write(&tmp, id).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(format!("{nanos:032}"))).map_err(|e| e.to_string())
}

/// Pending actions, oldest first; each is removed as it is read. One that
/// cannot be removed yet waits, or it would run again on every tick.
pub fn take_commands(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(commands(root)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| !n.to_string_lossy().starts_with('.'))
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|p| {
            let id = std::fs::read_to_string(&p).ok();
            std::fs::remove_file(&p).ok()?;
            id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        })
        .collect()
}

pub fn write_state(root: &Path, state: &State) -> Result<(), String> {
    let text = serde_json::to_string(state).map_err(|e| e.to_string())?;
    let tmp = state_path(root).with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, state_path(root)).map_err(|e| e.to_string())
}

pub fn read_state(root: &Path) -> Option<State> {
    serde_json::from_str(&std::fs::read_to_string(state_path(root)).ok()?).ok()
}

/// What the tray that runs here last published, if one does.
pub fn running_tray(root: &Path) -> Option<State> {
    read_state(root).filter(|state| alive(state.tray_pid))
}

/// Whether a process with this id is running.
#[cfg(unix)]
pub fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 checks for the process without sending anything.
    pid != 0 && unsafe { libc::kill(pid as i32, 0) } == 0
}

#[cfg(windows)]
pub fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    // SAFETY: the handle is checked, used and closed here. An exited process
    // can still be opened, so ask whether it has finished.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return false;
        }
        let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        CloseHandle(process);
        running
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_tray_that_quit_is_not_running() {
        assert!(alive(std::process::id()));
        assert!(!alive(0));
        // Any program that ends on its own: this one, listing no tests.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--list", "--exact", "nothing"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // `child` still holds the ended process, so its id is not reused.
        assert!(!alive(pid));
    }

    #[test]
    fn typed_actions_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let action = Action::SetPrice {
            model: "model".into(),
            price: crate::app_config::FREE,
        };
        send_action(dir.path(), &action).unwrap();
        let commands = take_commands(dir.path());
        assert_eq!(
            serde_json::from_str::<Action>(&commands[0]).unwrap(),
            action
        );
    }

    #[test]
    fn commands_arrive_once_in_order_and_state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        send(dir.path(), "public").unwrap();
        send(dir.path(), "compute").unwrap();
        assert_eq!(take_commands(dir.path()), ["public", "compute"]);
        assert!(take_commands(dir.path()).is_empty());
        let s = State {
            status: "Sharing".into(),
            sharing: true,
            ..Default::default()
        };
        write_state(dir.path(), &s).unwrap();
        assert_eq!(read_state(dir.path()), Some(s));
    }
}
