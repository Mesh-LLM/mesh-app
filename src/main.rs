#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use mesh_tray::{identity, login, settings};
mod invites;
use mesh_tray::lifecycle;
#[cfg(target_os = "macos")]
mod native;
#[cfg(not(target_os = "macos"))]
#[path = "native_portable.rs"]
mod native;
mod pay_menu;
use mesh_tray::payment_reset;
mod settings_actions;
mod share_menu;
use mesh_tray::status;

use lifecycle::Engine;
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const POLL: Duration = Duration::from_secs(3);

/// How many answers in a row can be missing before the engine counts as silent:
/// on a busy PC one takes longer than the time it is given.
const LATE_ANSWERS: u32 = 3;
const NO_ANSWER: &str = "Mesh does not answer";

/// How long an engine must stay up before its next stop counts as a first one.
/// It answers before its model is loaded, and a graphics driver can end it
/// later, every time.
const STABLE: Duration = Duration::from_secs(10 * 60);

/// How often the size of mesh.log is looked at.
const LOG_LOOK: Duration = Duration::from_secs(10 * 60);

/// Before offering the engine a price it did not take again.
const PRICE_RETRY: Duration = Duration::from_secs(30);
/// Offers to an engine that has no payments plugin, as far as it says: one
/// whose plugin is still starting answers the same, so it gets five minutes.
const PRICE_TRIES: u32 = 10;

/// The prices one engine run did not take.
#[derive(Default)]
struct PriceRefusals {
    pid: u32,
    count: u32,
    seen: Vec<mesh_tray::payments::Error>,
}

impl PriceRefusals {
    /// Note a refusal: whether to log it, which each reason is worth once, and
    /// whether to try again.
    fn note(&mut self, pid: u32, error: mesh_tray::payments::Error) -> (bool, bool) {
        if self.pid != pid {
            *self = Self {
                pid,
                ..Default::default()
            };
        }
        self.count += 1;
        let again = error != mesh_tray::payments::Error::Unavailable || self.count < PRICE_TRIES;
        let new = !self.seen.contains(&error);
        if new {
            self.seen.push(error);
        }
        (new, again)
    }
}

/// Before looking again whether what kept the engine from starting is gone.
const IN_THE_WAY: Duration = Duration::from_secs(15);

/// How often to look for another engine while ours shares.
const OTHER_ENGINE_LOOK: Duration = Duration::from_secs(60);

/// How often to see whether a model that could not be fetched now can be.
const FETCH_LOOK: Duration = Duration::from_secs(15);

/// When to try again without an answer: the engine can know a way that this app
/// does not, such as a proxy that is only set in Windows.
const FETCH_ANYWAY: Duration = Duration::from_secs(30 * 60);

/// How often to look for memory or disk space again when a model waits for it.
const ROOM_LOOK: Duration = Duration::from_secs(60);

const PORT_TAKEN: &str = "is already in use. Existing service left unchanged.";
const PORT_KEPT: &str = "can't be used on";

/// Why the engine can't start with `port`, which gave `error` when opened.
fn port_in_the_way(port: u16, error: std::io::ErrorKind) -> String {
    if error == std::io::ErrorKind::AddrInUse {
        format!("Port {port} {PORT_TAKEN}")
    } else {
        format!("Port {port} {PORT_KEPT} {}.", mesh_tray::THIS_COMPUTER)
    }
}

/// What to do about `error`, when it is not this app that failed: something
/// else on this computer is in the way, and it only has to leave.
fn way_out(error: &str) -> Option<&'static str> {
    if error.contains(PORT_TAKEN) {
        Some("Nothing is wrong with the app. Close the program that uses this port, or choose another port in Settings, under Advanced. It can be Mesh, open in another account of this computer. Mesh starts by itself once the port is free.")
    } else if error.contains(PORT_KEPT) {
        Some("Nothing is wrong with the app. The system keeps this port for something else. Choose another port in Settings, under Advanced.")
    } else {
        None
    }
}

/// Wait before restarting after the `n`th failed start or unexpected exit in a
/// row.
fn restart_delay(n: u32) -> Duration {
    match n {
        0 => POLL,
        1 => Duration::from_secs(60),
        2 => Duration::from_secs(5 * 60),
        _ => Duration::from_secs(15 * 60),
    }
}

/// The failures that still count once an engine has been `up` for that long.
fn failures_in_a_row(failures: u32, up: Duration) -> u32 {
    if up >= STABLE {
        0
    } else {
        failures
    }
}

/// When the next try comes.
fn again(wait: Duration) -> String {
    match wait.as_secs() / 60 {
        0 => "Trying again in a few seconds.".into(),
        min => format!("Trying again in {min} min."),
    }
}

/// `error`, and when the next try comes.
fn retried(error: &str, wait: Duration) -> String {
    let stop = if error.ends_with('.') { "" } else { "." };
    format!("{error}{stop} {}", again(wait))
}

/// How long a Mesh that quits may take: an engine that does not answer is given
/// a minute before the end.
const QUIT_PATIENCE: Duration = Duration::from_secs(75);

/// Make this process the one Mesh of this profile. `None`: another one runs,
/// and stays.
fn take_profile(root: &std::path::Path) -> Result<Option<std::fs::File>, String> {
    let begun = Instant::now();
    // Since when the other one does not say that it runs.
    let mut silent = None;
    loop {
        let taken = match identity::lock_profile(root) {
            Ok(lock) => return Ok(Some(lock)),
            Err(e) => e,
        };
        let late = match mesh_tray::panel_ipc::running_tray(root) {
            Some(tray) if !tray.quitting => return Ok(None),
            // Closed and opened again: the last one waits for its engine.
            Some(_) => begun.elapsed() >= QUIT_PATIENCE,
            // After a double click the other has only just started, and takes a
            // moment to say that it runs.
            None => silent.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(10),
        };
        if late {
            return Err(taken);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Explorer lets people open a program inside a zip file, and then extracts
/// that one file alone, to a temporary folder.
fn opened_alone(exe: &std::path::Path) -> Result<(), String> {
    if !cfg!(windows) || exe.with_file_name("mesh-panel.exe").is_file() {
        return Ok(());
    }
    Err("The files that belong beside this program are missing. If you opened it inside a zip file, extract the whole file first, then open mesh-tray.exe in the new folder.".into())
}

/// Told to the app by its installer: make the Mesh that is open quit.
const QUIT_ARG: &str = "--quit";

/// Told to the app by its uninstaller, once no Mesh is open.
const CLEAN_ARG: &str = "--remove-engine-files";

/// Ask the Mesh that is open, if any, to quit, and wait until it has: Windows
/// neither replaces nor removes programs that run.
fn quit_open_mesh(root: &std::path::Path, patience: Duration) -> Result<(), String> {
    // Held for as long as a tray runs, until its engine has stopped.
    let open = || root.join("profile.lock").exists() && identity::lock_profile(root).is_err();
    if !open() {
        return Ok(());
    }
    mesh_tray::panel_ipc::send(root, "quit")?;
    let deadline = Instant::now() + patience;
    while open() {
        if Instant::now() >= deadline {
            return Err("Mesh is still open. Quit it from its icon, then try again.".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // The panel looks once a second whether the tray is gone.
    std::thread::sleep(Duration::from_secs(2));
    Ok(())
}

/// Whether the engine must be replaced: it was started to share (`shared`) and
/// should not (`share`), the other way round, or with another model. A pause
/// does not wait for a model that is still loading, which is when it slows a
/// game down most. Anything else lets the start finish.
fn out_of_step(shared: bool, share: bool, model_changed: bool, starting: bool) -> bool {
    (shared && !share) || (!starting && (shared != share || model_changed))
}

/// What to say of an engine that stopped by itself and is started again after
/// `wait`. `no_files`: it could not download what it needs.
fn stopped_text(code: &str, no_files: bool, wait: Duration) -> String {
    if no_files {
        retried(mesh_tray::engine_runtime::FAILED, wait)
    } else if wait == POLL {
        "Mesh stopped, restarting…".into()
    } else {
        let error = retried(&format!("Mesh exited ({code})"), wait);
        format!("{error} Open Chat shows startup details.")
    }
}

struct Ui {
    /// What the engine is doing right now, e.g. "Loading Qwen3.8-27B…".
    status: MenuItem,
    tray: TrayIcon,
    /// What the tray did not take, and when to offer it again.
    unsaid: Option<(String, Instant)>,
}

impl Ui {
    /// Windows refuses this for an icon it does not show. That happens at
    /// sign-in, while its taskbar is still starting, and nothing else would
    /// bring the icon back.
    fn say(&mut self, tooltip: String) {
        self.unsaid = match self.tray.set_tooltip(Some(&tooltip)) {
            Ok(()) => None,
            Err(_) => Some((tooltip, Instant::now() + POLL)),
        };
    }

    fn say_again(&mut self) {
        if let Some((tooltip, _)) = self.unsaid.take_if(|(_, at)| Instant::now() >= *at) {
            let _ = self.tray.set_visible(true);
            self.say(tooltip);
        }
    }
}

struct App {
    settings: settings::Settings,
    pending_settings: Option<settings::Settings>,
    resetting: bool,
    retire_private: bool,
    root: PathBuf,
    ui: Option<Ui>,
    child: Option<Engine>,
    rx: Receiver<status::Snapshot>,
    tx: Sender<u16>,
    snapshot: status::Snapshot,
    next_poll: Instant,
    polling: bool,
    /// Answers missing in a row. Until there are too many, `snapshot` is the
    /// last one that came.
    late: u32,
    started: Option<Instant>,
    stopping: Option<Instant>,
    restart_at: Option<Instant>,
    /// Unexpected exits since an engine last stayed up; sets the next wait.
    restarts: u32,
    /// Since when this engine answers.
    up_since: Option<Instant>,
    /// What is wrong with the engine.
    error: Option<String>,
    /// Why the last action did nothing. Gone with the next one; the engine is
    /// fine, so this never stands in the way of Chat.
    action_error: Option<String>,
    /// Log length when the current run was started, so a fatal line from an
    /// earlier run is never quoted as this run's reason.
    log_mark: u64,
    next_log_look: Instant,
    open_when_ready: Option<&'static str>,
    exit: bool,
    /// Started by the system at sign-in: nobody asked for a window.
    at_login: bool,
    pay: pay_menu::Payments,
    share: share_menu::ShareControl,
    /// Whether the running engine was started serving.
    spawned_share: bool,
    /// The running engine shares as this computer's node.
    serves: bool,
    /// Looks whether another engine shares as the same node, now and then.
    other_engine: Option<std::thread::JoinHandle<bool>>,
    next_look: Instant,
    /// Looks whether the model that the engine could not get can be had now.
    fetch_look: Option<std::thread::JoinHandle<bool>>,
    next_fetch: Option<Instant>,
    /// When to try to fetch it whatever that says.
    fetch_by: Option<Instant>,
    /// Starts in a row for that model; sets the next wait.
    fetches: u32,
    /// What keeps a model from being shared, and when to look again.
    hold: Option<Hold>,
    next_room: Instant,
    awake: mesh_tray::awake::Awake,
    /// Model the running engine was started with.
    spawned_model: Option<String>,
    /// The running engine serves the models its own config declares.
    config_models: bool,
    /// Tray-owned preferences (`mesh-app.toml`), changed through panel actions.
    app: mesh_tray::app_config::AppConfig,
    /// (pid, model, price) last pushed to the engine.
    applied_price: Option<(u32, String, Option<mesh_tray::app_config::Price>)>,
    /// A price on its way to the engine, and whether the engine took it.
    price_push: Option<std::thread::JoinHandle<Result<(), mesh_tray::payments::Error>>>,
    price_refusals: PriceRefusals,
    /// Not before this, after a push the engine did not take.
    price_retry: Option<Instant>,
    published: Option<mesh_tray::panel_ipc::State>,
    /// Settings clicks while the panel is open (see `panel_ipc::State::raise`).
    raise: u64,
    automatic_model: Option<String>,
    available_models: Vec<String>,
    memory_choices: Vec<u16>,
    command_revision: u64,
    /// BTC/USD in cents (0 = unknown), refreshed in the background.
    usd_per_btc: std::sync::Arc<std::sync::atomic::AtomicU64>,
    newer: mesh_tray::updates::Newer,
}

/// macOS draws the alpha as a template on light and dark menu bars; elsewhere
/// the mark sits on its own tile, since a taskbar can be either.
#[cfg(target_os = "macos")]
const ICON: &[u8] = include_bytes!("../assets/mesh-tray-template.rgba");
#[cfg(not(target_os = "macos"))]
const ICON: &[u8] = include_bytes!("../assets/mesh-tray.rgba");

fn icon() -> Icon {
    Icon::from_rgba(ICON.to_vec(), 32, 32).expect("valid bundled icon")
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn bundled_icon_has_transparency_and_visible_pixels() {
        super::icon();
        let rgba = super::ICON;
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 0));
        assert!(rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 255));
    }
}

/// The ladder models this machine can serve within the memory limit.
fn available_models(limit: Option<u16>) -> Vec<String> {
    mesh_tray::app_config::LADDER
        .iter()
        .filter(|r| mesh_tray::model_selection::fits(r.model, limit))
        .map(|r| r.model.to_string())
        .collect()
}

/// Open a file in the user's own editor, or its folder when nothing opens it.
fn show_file(path: Result<PathBuf, String>) {
    let shown = path.and_then(|path| {
        open::that(&path)
            .or_else(|_| open::that(path.parent().unwrap_or(&path)))
            .map_err(|e| format!("{}: {e}", path.display()))
    });
    if let Err(e) = shown {
        native::notice("Could not open the file", &e);
    }
}

/// Why no model is shared for now, although sharing is on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Hold {
    Memory,
    /// To download this model, and the GB to free first.
    Disk(String, u64),
    /// To download this model, on a connection that counts what it carries.
    DataLimit(String),
    /// Another engine on this computer shares as the same node.
    Elsewhere,
    /// The folder the user chose for the models, on a drive that was unplugged.
    Folder,
}

/// The model to share, or why there is none.
type Picked = (Option<String>, Option<Hold>);

impl Hold {
    fn line(&self) -> String {
        match self {
            Self::Memory => {
                let gb = mesh_tray::model_selection::FREE_FOR_A_MODEL;
                format!("Waiting for {gb} GB of free memory")
            }
            Self::Disk(model, _) => {
                let label = mesh_tray::app_config::label(model);
                format!("Not enough disk space for {label}")
            }
            Self::DataLimit(_) => "Waiting for an unmetered network".into(),
            Self::Elsewhere => "Another Mesh shares already".into(),
            Self::Folder => "The models folder is gone".into(),
        }
    }

    fn hint(&self) -> String {
        match self {
            Self::Memory => "Close some programs.".into(),
            Self::Disk(_, gb) => format!("Free {gb} GB more."),
            Self::DataLimit(model) => {
                let label = mesh_tray::app_config::label(model);
                format!(
                    "{label} is not on this PC yet, and Windows says this connection is \
                     metered. To download on it anyway, turn that off for this network in \
                     Windows Settings."
                )
            }
            Self::Elsewhere => {
                "It was started outside this app. Stop it to share from here.".into()
            }
            Self::Folder => {
                "Plug its drive in again, or choose another folder under Advanced.".into()
            }
        }
    }
}

impl App {
    fn new(root: PathBuf, settings: settings::Settings) -> Self {
        let (tx, jobs) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(port) = jobs.recv() {
                if results.send(status::snapshot(port)).is_err() {
                    break;
                }
            }
        });
        let app = mesh_tray::app_config::AppConfig::load(&root);
        let share = share_menu::ShareControl::new(&settings.share_rules, &root);
        Self {
            share,
            spawned_share: false,
            serves: false,
            other_engine: None,
            next_look: Instant::now(),
            spawned_model: None,
            app,
            applied_price: None,
            published: None,
            raise: 0,
            automatic_model: mesh_tray::model_selection::local_model(settings.memory_limit_gb)
                .ok()
                .flatten(),
            available_models: available_models(settings.memory_limit_gb),
            memory_choices: mesh_tray::model_selection::memory_choices(),
            command_revision: 0,
            usd_per_btc: mesh_tray::fx::spawn_refresher(),
            newer: mesh_tray::updates::watch(),
            root,
            settings,
            pending_settings: None,
            resetting: false,
            retire_private: false,
            ui: None,
            child: None,
            rx,
            tx,
            snapshot: status::Snapshot::default(),
            next_poll: Instant::now(),
            polling: false,
            late: 0,
            started: None,
            stopping: None,
            restart_at: None,
            restarts: 0,
            up_since: None,
            fetch_look: None,
            next_fetch: None,
            fetch_by: None,
            hold: None,
            next_room: Instant::now(),
            awake: Default::default(),
            fetches: 0,
            error: None,
            action_error: None,
            price_push: None,
            price_refusals: PriceRefusals::default(),
            price_retry: None,
            config_models: false,
            log_mark: 0,
            next_log_look: Instant::now(),
            open_when_ready: None,
            exit: false,
            at_login: false,
            // Side-effect free file check; the wallet itself is Mesh's.
            pay: pay_menu::Payments::new(settings::mesh_profile().ok()),
        }
    }

    fn build(&mut self) -> Result<(), String> {
        let menu = Menu::new();
        let chat = MenuItem::with_id("chat", "Chat", true, None);
        let panel = MenuItem::with_id("panel", "Settings…", true, None);
        let quit = MenuItem::with_id("quit", "Quit Mesh", true, None);
        let status = MenuItem::with_id("status", status::STARTING, false, None);
        // Every control lives in the panel; the tray menu stays minimal.
        menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &panel,
            &chat,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_icon(icon())
            .with_icon_as_template(true)
            .with_tooltip("Mesh")
            .build()
            .map_err(|e| e.to_string())?;
        self.ui = Some(Ui {
            status,
            tray,
            unsaid: None,
        });
        self.start();
        if !self.at_login {
            let _ = open_panel();
        }
        Ok(())
    }

    fn start(&mut self) {
        if self.child.is_some() {
            return;
        }
        self.restart_at = None;
        mesh_tray::model_fetch::keep_in(self.settings.models_folder.clone());
        let limit = self.settings.memory_limit_gb;
        self.automatic_model = mesh_tray::model_selection::local_model(limit)
            .ok()
            .flatten();
        self.available_models = available_models(limit);
        self.next_room = Instant::now() + ROOM_LOOK;
        self.error = None;
        mesh_tray::startup_log::trim(&self.root);
        self.log_mark = std::fs::metadata(self.root.join("mesh.log"))
            .map(|m| m.len())
            .unwrap_or(0);
        // Only a click gets past this one, so it is not tried again.
        if mesh_tray::private_reset::pending(&self.root) {
            self.error =
                Some("An interrupted reset must finish first. Choose Reset settings.".into());
            return;
        }
        match self.spawn() {
            Ok(child) => {
                self.child = Some(child);
                self.up_since = None;
                self.late = 0;
                self.started = Some(Instant::now());
                self.spawned_share = self.effective_share();
            }
            // Often passing: after a crash, the last engine holds its ports
            // until it has stopped.
            Err(e) => {
                let wait = if way_out(&e).is_some() {
                    // Not a failure to space out: it costs nothing to look.
                    self.restart_at = Some(Instant::now() + IN_THE_WAY);
                    IN_THE_WAY
                } else {
                    self.retry_later()
                };
                self.error = Some(retried(&e, wait));
            }
        }
    }

    /// Whether to keep the last answer: a missing one says nothing of what the
    /// engine does, and the panel would say that nothing is shared.
    fn answer_is_late(&mut self, new: &status::Snapshot) -> bool {
        let known = self.child.is_some() && self.stopping.is_none() && self.snapshot.running;
        if new.running || !known || self.late >= LATE_ANSWERS {
            self.late = 0;
            return false;
        }
        self.late += 1;
        true
    }

    /// The engine runs and has answered before, but does not any more.
    fn silent(&self) -> bool {
        self.child.is_some()
            && self.up_since.is_some()
            && !self.snapshot.running
            && self.stopping.is_none()
            && self.pending_settings.is_none()
    }

    /// The engine answers.
    fn note_running(&mut self) {
        self.started = None;
        let up = self.up_since.get_or_insert_with(Instant::now).elapsed();
        self.restarts = failures_in_a_row(self.restarts, up);
    }

    /// Keep trying, slower each time.
    fn retry_later(&mut self) -> Duration {
        let wait = restart_delay(self.restarts);
        self.restarts += 1;
        self.restart_at = Some(Instant::now() + wait);
        wait
    }

    fn spawn(&mut self) -> Result<Engine, String> {
        for port in [self.settings.console_port, self.settings.api_port] {
            if let Some(error) = mesh_tray::advanced::port_error(port) {
                return Err(port_in_the_way(port, error));
            }
        }
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        // One machine identity, shared with the CLI and Buzz. Private verifies
        // it exists without unlocking it; the runtime child unlocks the key, so
        // the user sees one credential prompt, not two.
        let profile = settings::mesh_profile()?;
        if let Ok(true) = mesh_tray::wallet_setup::migrate_builtin_wallet(&profile) {
            eprintln!("Copied the built-in Lexe wallet to the installed wallet plugin's folder");
        }
        if matches!(
            self.settings.connection,
            settings::Connection::Private { .. }
        ) {
            identity::establish(&profile)?;
        }
        // Their `[[models]]` wins: a `--model` flag would beat the file, so when
        // the file names models the tray passes none and stays out of the way.
        let configured_models = mesh_tray::runtime_config::config_declares_models(&profile);
        let (mut model, mut hold) = if !self.effective_share() || configured_models {
            (None, None)
        } else {
            self.pick()?
        };
        // With nothing to share, this machine only uses the mesh. The engine
        // would not find a model by itself, and it does not start to share
        // without files that are up to 900 MB to fetch.
        let mut serve = self.effective_share() && (configured_models || model.is_some());
        // So does it beside an engine that shares as the same node: ours then
        // has a key of its own, and Chat goes on.
        if serve && mesh_tray::other_engine::shares_our_node(None) {
            eprintln!("Another engine shares as this node, ours does not share");
            (serve, model, hold) = (false, None, Some(Hold::Elsewhere));
        }
        self.serves = serve;
        if self.spawned_model != model {
            // A new choice has not failed yet.
            self.fetches = 0;
            self.next_fetch = None;
            self.fetch_by = None;
        }
        self.spawned_model = model.clone();
        self.hold = hold;
        self.config_models = configured_models;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("mesh.log"))
            .map_err(|e| e.to_string())?;
        {
            use std::io::Write;
            // First run on a machine with no engine config gets one, with
            // thinking off for tray chat. An existing config is the user's and
            // is reported, never replaced.
            match mesh_tray::runtime_config::ensure_first_run(&profile)? {
                mesh_tray::runtime_config::Config::Created(path) => {
                    writeln!(
                        &log,
                        "Tray wrote first-run engine config: {}",
                        path.display()
                    )
                }
                mesh_tray::runtime_config::Config::Existing(path) => {
                    writeln!(
                        &log,
                        "Engine config is yours, left alone: {}",
                        path.display()
                    )
                }
            }
            .map_err(|e| e.to_string())?;
        }
        if serve {
            use std::io::Write;
            match model.as_deref() {
                Some(model) => writeln!(&log, "Tray selected model: {model}"),
                None => writeln!(
                    &log,
                    "Tray model: none, {} declares its own models",
                    profile.join("config.toml").display()
                ),
            }
            .map_err(|e| e.to_string())?;
        }
        let download_progress = mesh_tray::engine_runtime::progress_file(&self.root);
        // Left over if the last engine was stopped halfway through.
        let _ = std::fs::remove_file(&download_progress);
        Engine::start(lifecycle::EngineSpec {
            settings: self.settings.clone(),
            profile,
            model,
            share_compute: serve,
            isolated_network: false,
            download_progress: Some(download_progress),
        })
    }

    fn open(&mut self, path: &'static str) {
        if self.child.is_none() || (self.error.is_some() && !self.snapshot.running) {
            let log = self.root.join("mesh.log");
            let message = self.error.as_deref().unwrap_or("Mesh is not running");
            // Native text viewer, not a second settings application. Works even
            // when startup failed before the management server could exist.
            let details = self.root.join("STARTUP_ERROR.txt");
            // The runtime's own last words, so the reason is in front of the
            // user instead of in a log they have to go and read.
            let reason = match mesh_tray::startup_log::reason(&log, self.log_mark) {
                Some(reason) => match mesh_tray::startup_log::advice(&reason) {
                    Some(advice) => {
                        format!("Mesh said:\n\n{reason}\n\nWhat that means:\n\n{advice}\n\n")
                    }
                    None => format!("Mesh said:\n\n{reason}\n\n"),
                },
                None => String::new(),
            };
            let advice = way_out(message).unwrap_or("Quit and reopen Mesh after fixing the installation. Reset tray settings restores launcher defaults, not the engine installation.");
            let body = format!(
                "Mesh needs attention\n\n{message}\n\n{reason}{advice}\nRuntime log: {}\n",
                log.display()
            );
            if std::fs::write(&details, body).is_ok() {
                let _ = open::that(details);
            }
            return;
        }
        if self.snapshot.running {
            if let Err(e) = open::that(format!(
                "http://127.0.0.1:{}{path}",
                self.settings.console_port
            )) {
                self.action_error = Some(format!("Could not open browser: {e}"));
            }
        } else {
            self.open_when_ready = Some(path);
        }
    }

    fn quit(&mut self) {
        self.restart_at = None;
        self.resetting = false;
        self.pending_settings = None;
        self.retire_private = false;
        if self.stopping.is_some() {
            return;
        }
        let Some(child) = &mut self.child else {
            self.exit = true;
            return;
        };
        match lifecycle::request_stop(child) {
            Ok(()) => self.stopping = Some(Instant::now()),
            Err(e) => self.error = Some(e),
        }
    }

    /// One line for the top of the menu: what the engine is doing now.
    fn status_line(&self) -> String {
        if let Some(error) = &self.error {
            return error
                .lines()
                .next()
                .unwrap_or("Mesh needs attention")
                .to_string();
        }
        if self.quitting() {
            return "Mesh is closing…".into();
        }
        if self.stopping.is_some() || self.pending_settings.is_some() {
            return "Mesh is restarting…".into();
        }
        if self.silent() {
            return NO_ANSWER.into();
        }
        if self.child.is_none() || !self.snapshot.running {
            if let Some(line) = self
                .child
                .as_ref()
                .and_then(|_| mesh_tray::engine_runtime::status(&self.root))
            {
                return line;
            }
            let joining = !self.settings.joins().is_empty();
            let since = self.started.map(|at| at.elapsed()).unwrap_or_default();
            return status::starting(joining, since, cfg!(target_os = "macos")).into();
        }
        if let Some(line) = self.waiting() {
            return line;
        }
        // Engine ids can be content hashes; show the ladder name instead.
        let mut text = status::describe(&self.snapshot);
        if let Some(label) = self
            .spawned_model
            .as_deref()
            .map(mesh_tray::app_config::label)
        {
            for id in &self.snapshot.serving_models {
                let short = id.rsplit('/').next().unwrap_or(id);
                text = text.replace(id.as_str(), label).replace(short, label);
            }
        }
        text
    }

    /// What keeps the model that the engine was started to share from being
    /// shared.
    fn waiting(&self) -> Option<String> {
        let engine = &self.snapshot;
        if let Some(hold) = self.hold.as_ref().filter(|_| engine.running) {
            return Some(hold.line());
        }
        let ours = self.spawned_model.is_some() || self.config_models && self.serves;
        if !engine.running || engine.by_hand || !ours {
            return None;
        }
        let fetching = status::stage(engine) == status::Stage::Fetching;
        match self.spawned_model.as_deref() {
            Some(model) => {
                let progress = fetching
                    .then(|| mesh_tray::model_fetch::progress(model))
                    .flatten();
                let label = mesh_tray::app_config::label(model);
                status::waiting(engine, label, progress.as_deref())
            }
            None => status::waiting(engine, "your model", None),
        }
    }

    /// The same for the panel, which has room to say what to do.
    fn waiting_and_hint(&self) -> Option<String> {
        use status::Stage;
        if self.silent() {
            return Some(format!(
                "{NO_ANSWER}. If this lasts, choose Restart Mesh under Advanced."
            ));
        }
        let line = self.waiting()?;
        if let Some(hold) = &self.hold {
            let hint = hold.hint();
            return Some(format!("{line}. {hint} Mesh looks again every minute."));
        }
        let hint = match (status::stage(&self.snapshot), &self.spawned_model) {
            (Stage::NotFetched, Some(_)) => {
                "Check your connection and disk space. Mesh keeps trying."
            }
            (Stage::NotLoaded, Some(_)) => {
                "Another program may use the memory it needs. Mesh keeps trying, or choose another model."
            }
            (Stage::NotFetched | Stage::NotLoaded, None) => {
                "Check it in the engine config, then turn sharing off and on."
            }
            _ => return Some(line),
        };
        Some(format!("{line}. {hint}"))
    }

    /// What this PC should not fall asleep in, and how far it is.
    fn at_work(&self) -> Option<String> {
        use status::Stage;
        self.child.as_ref()?;
        let engine = &self.snapshot;
        if !engine.running {
            return mesh_tray::engine_runtime::status(&self.root);
        }
        if let Some(a) = engine.activity.filter(|a| a.active > 0) {
            let now = (a.active, a.completed, a.output_tokens);
            return Some(format!("answering {now:?}"));
        }
        let work = self.waiting().filter(|_| self.hold.is_none())?;
        match status::stage(engine) {
            // The line is too coarse: 1% of a large model can take long.
            Stage::Fetching => Some(format!("{work} {}", mesh_tray::model_fetch::coming_in())),
            Stage::Loading => Some(work),
            _ => None,
        }
    }

    /// The user wants this PC on while it shares, and it does. Or it will once
    /// they are away, which it would sleep through.
    fn stays_on(&self) -> bool {
        let shares = self.snapshot.running && status::stage(&self.snapshot) == status::Stage::Ready;
        self.settings.share_rules.stay_awake
            && self.settings.share_compute
            && self.child.is_some()
            && (shares || self.share.waits_for_you_to_leave())
    }

    fn pay_target(&self) -> Option<(u16, u32)> {
        let child = self.child.as_ref()?;
        (self.snapshot.running
            && !self.resetting
            && self.stopping.is_none()
            && self.pending_settings.is_none())
        .then(|| (self.settings.console_port, child.id()))
    }

    /// One action, from the tray menu or the panel.
    fn dispatch(&mut self, id: &str) {
        if self.resetting && id != "quit" {
            return;
        }
        self.action_error = None;
        if let Ok(action) = serde_json::from_str::<mesh_tray::panel_ipc::Action>(id) {
            self.change_preference(action);
            return;
        }
        let target = self.pay_target();
        let models = self.snapshot.serving_models.clone();
        if id.starts_with("pay:") && !settings::payments_visible(&self.settings.connection) {
            return;
        }
        if self.pay.click(id, target, &models) {
            return;
        }
        if id.starts_with("share:") {
            self.change_share_rules(id);
            return;
        }
        match id {
            "goose" | "pi" => {
                let result = (|| {
                    if self.stopping.is_some() || self.pending_settings.is_some() {
                        return Err("Wait for Mesh to finish restarting.".to_string());
                    }
                    mesh_tray::agent_launch::find_agent(id)
                        .ok_or_else(|| format!("Install {id} first, then try again."))?;
                    let model = mesh_tray::agent_launch::model(self.settings.api_port)?;
                    let Some(folder) = rfd::FileDialog::new()
                        .set_title(format!("Choose {id}'s working folder"))
                        .pick_folder()
                    else {
                        return Ok(());
                    };
                    if id == "pi" && !native::confirm(
                        "Open Pi in this folder?",
                        "Pi can read files and execute shell commands without asking for approval. Only open a folder you trust.",
                        "Open Pi",
                    ) {
                        return Ok(());
                    }
                    mesh_tray::agent_launch::launch(
                        id,
                        &self.root,
                        &folder,
                        self.settings.api_port,
                        &model,
                    )
                })();
                if let Err(error) = result {
                    native::notice("Could not launch agent", &error);
                }
            }
            "chat" => self.open("/chat"),
            "console" => self.open("/"),
            "panel" => {
                if !open_panel() {
                    self.raise += 1;
                    self.publish_state();
                }
            }
            "compute" => self.toggle_compute(),
            "models-folder" => self.choose_models_folder(),
            "models-folder-usual" => {
                let mut next = self.settings.clone();
                if next.models_folder.take().is_some() {
                    self.queue_settings(next);
                }
            }
            "update" => {
                if let Some(Err(e)) = self.newer.page().map(open::that) {
                    self.action_error = Some(format!("Could not open browser: {e}"));
                }
            }
            "login" => {
                let on = login::enabled() == Some(true);
                self.action_error = login::set(!on).err();
            }
            "public" => self.change_mode(settings::Connection::Automatic),
            "private" => self.change_mode(settings::Connection::Private { invite: None }),
            "invite" => self.invite(),
            "join" => self.join(),
            "reset" => self.reset_settings(),
            // Also how an edited engine config is applied.
            "restart" if !self.compute_view().1 => self.queue_settings(self.settings.clone()),
            "config" => show_file(settings::mesh_profile().map(|p| p.join("config.toml"))),
            "log" => show_file(Ok(self.root.join("mesh.log"))),
            "quit" => self.quit(),
            _ => {}
        }
    }

    fn change_preference(&mut self, action: mesh_tray::panel_ipc::Action) {
        use mesh_tray::panel_ipc::Action;
        if self.compute_view().1 {
            self.action_error = Some(mesh_tray::panel_ipc::BUSY.into());
            return;
        }
        let mut next = self.app.clone();
        let model_changed = match action {
            Action::SetMemoryLimit(_) | Action::SetShowHost(_) | Action::SetPorts { .. } => {
                self.change_advanced(action);
                return;
            }
            Action::SetSpending {
                enabled,
                daily_limit_sats,
            } => {
                if settings::payments_visible(&self.settings.connection) {
                    self.pay
                        .set_spending(self.pay_target(), enabled, &daily_limit_sats);
                }
                return;
            }
            Action::SetModel(model) => {
                if model
                    .as_ref()
                    .is_some_and(|m| !self.available_models.contains(m))
                {
                    self.action_error = Some("That model is not available on this machine.".into());
                    return;
                }
                let changed = next.model != model;
                next.model = model;
                changed
            }
            Action::SetPrice { model, price } => {
                if !settings::payments_visible(&self.settings.connection)
                    || !self.available_models.contains(&model)
                {
                    return;
                }
                next.prices.insert(model, price);
                false
            }
        };
        match next.save(&self.root) {
            Ok(()) => {
                self.app = next;
                // Also when the last one failed and waits for its next try: a
                // smaller model is what gets out of that.
                if model_changed && (self.child.is_some() || self.restart_at.is_some()) {
                    self.queue_settings(self.settings.clone());
                }
            }
            Err(e) => self.action_error = Some(format!("Could not save preferences: {e}")),
        }
    }

    /// What the panel shows; written only when it changes.
    fn publish_state(&mut self) {
        let (sharing, busy) = self.compute_view();
        let ready = self.snapshot.running && status::stage(&self.snapshot) == status::Stage::Ready;
        let model = self
            .spawned_model
            .as_deref()
            .filter(|_| ready)
            .map(|m| mesh_tray::app_config::label(m).to_string())
            .or_else(|| status::served_name(&self.snapshot));
        let model_id = self.spawned_model.clone().filter(|_| ready);
        let state = mesh_tray::panel_ipc::State {
            model_id,
            goose_available: mesh_tray::agent_launch::offered("goose"),
            pi_available: mesh_tray::agent_launch::offered("pi"),
            api_port: self.settings.api_port,
            console_port: self.settings.console_port,
            memory_limit_gb: self.settings.memory_limit_gb,
            memory_choices: self.memory_choices.clone(),
            models_folder: mesh_tray::model_fetch::our_hub()
                .filter(|_| cfg!(not(target_os = "macos")))
                .map(|folder| folder.display().to_string()),
            models_folder_chosen: self.settings.models_folder.is_some(),
            show_host: self.settings.show_host,
            at_login: login::enabled(),
            rules: self.settings.share_rules.clone(),
            preferences: self.app.clone(),
            automatic_model: self.automatic_model.clone(),
            available_models: self.available_models.clone(),
            command_revision: self.command_revision,
            error: self.error.clone(),
            action_error: self.action_error.clone(),
            stopped: self.child.is_none() && self.error.is_some(),
            starting: self.starting(),
            status: self.status_line(),
            sharing,
            busy,
            share_status: self.share.status_text(&self.settings.share_rules, sharing),
            waiting: self.waiting_and_hint(),
            serving: model,
            public: settings::payments_visible(&self.settings.connection),
            balance_sats: self.pay.balance().map(|m| m / 1000),
            wallet: self.pay.has_wallet(),
            spending: self.pay.spending(),
            spending_busy: self.pay.spending_busy(),
            spending_error: self.pay.spending_error(),
            funding: self.pay.funding(),
            usd_per_btc_cents: Some(self.usd_per_btc.load(std::sync::atomic::Ordering::Relaxed))
                .filter(|c| *c > 0),
            update: self.newer.page().is_some(),
            activity: self.snapshot.activity.filter(|_| self.snapshot.running),
            tray_pid: std::process::id(),
            quitting: self.quitting(),
            raise: self.raise,
        };
        if self.published.as_ref() != Some(&state) {
            // Cache only on success, so a failed write retries next tick.
            if mesh_tray::panel_ipc::write_state(&self.root, &state).is_ok() {
                self.published = Some(state);
            }
        }
    }

    fn tick(&mut self) {
        let mut ids: Vec<String> = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            ids.push(event.id.as_ref().to_string());
        }
        ids.extend(mesh_tray::panel_ipc::take_commands(&self.root));
        for id in ids {
            self.dispatch(&id);
            self.command_revision = self.command_revision.wrapping_add(1);
        }
        while let Ok(snapshot) = self.rx.try_recv() {
            self.polling = false;
            if self.answer_is_late(&snapshot) {
                continue;
            }
            let known = self.snapshot.model_error.take();
            // A listener is not permission to adopt or display an unrelated instance.
            self.snapshot = if self
                .child
                .as_ref()
                .is_some_and(|child| snapshot.pid == Some(child.id()))
            {
                snapshot
            } else {
                status::Snapshot::default()
            };
            let error = self.snapshot.model_error.as_deref();
            if let Some(error) = error.filter(|e| known.as_deref() != Some(*e)) {
                eprintln!("The engine gave up on a model: {error}");
            }
            if self.snapshot.running {
                self.note_running();
                if let Some(path) = self.open_when_ready.take() {
                    self.open(path);
                }
            }
        }
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(Some(code)) => {
                    self.child = None;
                    // Clear this child's deadline before apply_pending can start a new one.
                    self.started = None;
                    self.snapshot = status::Snapshot::default();
                    if self.stopping.take().is_some() {
                        // A reset needs a clean stop. For anything else, an
                        // engine that crashed on its way out, or just before it
                        // was asked, is just as gone.
                        let crashed = code.starts_with(lifecycle::STOPPED_WITH)
                            || code.starts_with(lifecycle::EXITED);
                        let gone = code == "stopped" || (crashed && !self.retire_private);
                        if !gone {
                            self.pending_settings = None;
                            self.retire_private = false;
                            self.error = Some(format!("Shutdown was not verified: {code}. Quit and reopen Mesh. Reset was not completed."));
                        } else if self.pending_settings.is_some() {
                            self.apply_pending();
                        } else {
                            self.exit = true;
                        }
                    } else {
                        if !self.resetting {
                            // A start can fail on an unanswered keychain
                            // prompt or a dropped network, and should recover
                            // without a relaunch.
                            let wait = self.retry_later();
                            let no_files = mesh_tray::engine_runtime::failed(&self.root);
                            self.error = Some(stopped_text(&code, no_files, wait));
                        } else {
                            self.error = Some(format!(
                                "Mesh exited ({code}). Choose Open Chat to see startup details, then quit and reopen Mesh."
                            ));
                        }
                    }
                }
                Err(e) => self.error = Some(format!("Cannot check Mesh process: {e}")),
                Ok(None) => {}
            }
        }
        if self.restart_at.is_some_and(|at| Instant::now() >= at) && !self.exit {
            self.restart_at = None;
            // Never bypass the SDK's unproven-exit guard to start a second runtime.
            match Engine::verify_restart_safe() {
                Ok(()) => self.start(),
                Err(e) => self.error = Some(e),
            }
        }
        if self
            .stopping
            .is_some_and(|at| at.elapsed() > Duration::from_secs(20))
        {
            self.error = Some(
                "Mesh is still stopping…\nWaiting for the owned engine to exit before applying the change. No other processes were stopped."
                    .into(),
            );
        }
        if Instant::now() >= self.next_log_look {
            self.next_log_look = Instant::now() + LOG_LOOK;
            if mesh_tray::startup_log::trim(&self.root) {
                self.log_mark = 0;
            }
        }
        // Changing items while the user has the menu open makes macOS close
        // it; cosmetic updates wait until it is closed.
        let menu_open = native::menu_open();
        self.share.tick();
        self.follow_share_rules(Self::pick);
        self.give_way();
        self.fetch_again();
        self.share_once_there_is_room(Self::pick);
        if !menu_open {
            let text = self.status_line();
            let line = menu_line(&text, self.error.is_some());
            if let Some(ui) = &mut self.ui {
                if ui.status.text() != line {
                    ui.status.set_text(line);
                    ui.say(format!("Mesh · {text}"));
                }
                ui.say_again();
            }
        }
        let target = self.pay_target();
        let public = settings::payments_visible(&self.settings.connection);
        self.pay.tick(target, public);
        if self.pay.take_restart_request() {
            // Reload the engine so it discovers the newly installed wallet.
            self.queue_settings(self.settings.clone());
        }
        if let Some(id) = self.pay.take_replay(self.pay_target()).filter(|_| public) {
            let models = self.snapshot.serving_models.clone();
            self.pay.click(&id, self.pay_target(), &models);
        }
        if let Some(result) = self.pay.take_reset_result() {
            if self.resetting {
                self.complete_reset(result);
            }
        }
        self.apply_price();
        self.publish_state();
        if !self.polling && Instant::now() >= self.next_poll {
            self.polling = self.tx.send(self.settings.console_port).is_ok();
            self.next_poll = Instant::now() + POLL;
            let work = self.at_work();
            self.awake.follow(work, self.stays_on());
        }
    }
    /// The engine is coming up and no change waits to be applied.
    fn starting(&self) -> bool {
        self.started.is_some()
            && self.stopping.is_none()
            && self.pending_settings.is_none()
            && !self.resetting
    }

    /// Asked to quit: nothing comes after the engine that is stopping.
    fn quitting(&self) -> bool {
        self.exit || (self.stopping.is_some() && self.pending_settings.is_none())
    }

    /// Requested sharing state, and whether an engine restart is in flight.
    fn compute_view(&self) -> (bool, bool) {
        let busy = self.resetting
            || self.stopping.is_some()
            || self.pending_settings.is_some()
            || self.started.is_some();
        let sharing = self
            .pending_settings
            .as_ref()
            .map_or(self.settings.share_compute, |next| next.share_compute);
        (sharing, busy)
    }

    /// Push the panel's price for the served model once per engine run.
    /// Mesh owns pricing; this only replays the saved preference.
    fn apply_price(&mut self) {
        if let Some(push) = self.price_push.take_if(|push| push.is_finished()) {
            let taken = push
                .join()
                .unwrap_or(Err(mesh_tray::payments::Error::Transport));
            if let Err(e) = taken {
                let pid = self.applied_price.as_ref().map_or(0, |(pid, ..)| *pid);
                let line = format!("The engine did not take the panel's price: {e:?}");
                let (log, again) = self.price_refusals.note(pid, e);
                if log {
                    eprintln!("{line}");
                }
                if again {
                    self.applied_price = None;
                    self.price_retry = Some(Instant::now() + PRICE_RETRY);
                }
            }
        }
        if self.price_push.is_some() || self.price_retry.is_some_and(|at| Instant::now() < at) {
            return;
        }
        if !settings::payments_visible(&self.settings.connection) {
            return;
        }
        let (Some((port, pid)), Some(model)) = (
            self.pay_target(),
            self.snapshot.serving_models.first().cloned(),
        ) else {
            return;
        };
        // A model the engine config or the engine itself picked keeps the price
        // it was given there: "no price here" would erase it.
        let Some(spawned) = self.spawned_model.as_deref() else {
            return;
        };
        let price = self.app.price_for(spawned);
        let want = Some((pid, model.clone(), price));
        if self.applied_price == want {
            return;
        }
        self.applied_price = want;
        self.price_push = Some(std::thread::spawn(move || {
            use mesh_tray::payments::{Client, Command, Pricing};
            let value = price.map(|p| Pricing {
                input_msat_per_million: p.input_sats * 1000,
                output_msat_per_million: p.output_sats * 1000,
                cache_discount_percent: 0,
            });
            let pushed = Client::new(port).execute::<serde_json::Value>(&Command::SetPricing {
                model: model.clone(),
                value,
            });
            pushed.map(|_| eprintln!("Panel price for {model}: {price:?}"))
        }));
    }

    /// The user's choice, unless a sharing rule pauses it.
    fn effective_share(&self) -> bool {
        self.settings.share_compute && self.share.allows()
    }

    /// Whether this machine waits for no answer from the mesh.
    fn idle(&self) -> bool {
        self.snapshot.activity.unwrap_or_default().active == 0
    }

    /// Restart the engine when a rule flips whether it should serve.
    fn follow_share_rules(&mut self, pick: impl FnOnce(&Self) -> Result<Picked, String>) {
        let settled = self.child.is_some()
            && self.stopping.is_none()
            && self.pending_settings.is_none()
            && !self.resetting;
        let share = self.effective_share();
        let starting = self.started.is_some();
        if settled && self.spawned_share && !share && !self.serves {
            // It shares nothing: a pause changes nothing for it.
            self.spawned_share = false;
            self.hold = None;
            return;
        }
        if settled && !self.spawned_share && share && !starting {
            if !self.idle() {
                return;
            }
            // Nor does the end of a pause, where no model fits.
            if let (false, Ok((None, hold))) = (self.config_models, pick(self)) {
                self.spawned_share = true;
                self.hold = hold;
                return;
            }
        }
        let chosen = self.app.chosen_model(self.settings.memory_limit_gb);
        // The engine config wins over the panel's choice, so a difference there
        // is not a change to apply: restarting would find it again, forever.
        let current = match &self.hold {
            Some(Hold::Disk(model, _) | Hold::DataLimit(model)) => Some(model.as_str()),
            _ => self.spawned_model.as_deref(),
        };
        let model_changed = self.spawned_share
            && !self.config_models
            && !matches!(self.hold, Some(Hold::Elsewhere | Hold::Folder))
            && chosen.is_some()
            && chosen != current;
        if settled && out_of_step(self.spawned_share, share, model_changed, starting) {
            self.queue_settings(self.settings.clone());
        }
    }

    /// Another engine can start as the same node while ours runs, or both can at
    /// sign-in, before either could see the other. Ours stops sharing, until the
    /// other one has stopped.
    fn give_way(&mut self) {
        let gave = self.hold == Some(Hold::Elsewhere);
        if let Some(look) = self.other_engine.take_if(|look| look.is_finished()) {
            let found = look.join().unwrap_or(gave);
            let changed = (found && self.serves) || (!found && gave && self.idle());
            if changed && self.settled() {
                eprintln!("Another engine shares as this node: {found}");
                self.queue_settings(self.settings.clone());
            }
        } else if self.other_engine.is_none()
            && (self.serves || gave)
            && self.snapshot.running
            && self.next_look <= Instant::now()
        {
            self.next_look = Instant::now() + OTHER_ENGINE_LOOK;
            let ours = self.settings.console_port;
            self.other_engine = Some(std::thread::spawn(move || {
                mesh_tray::other_engine::shares_our_node(Some(ours))
            }));
        }
    }

    /// Whether the engine runs and nothing is about to replace it.
    fn settled(&self) -> bool {
        self.snapshot.running
            && self.late == 0
            && self.child.is_some()
            && self.stopping.is_none()
            && self.pending_settings.is_none()
            && !self.resetting
    }

    /// The model to share, or what this PC has too little of right now for one.
    /// Neither when it is too small for any.
    fn pick(&self) -> Result<Picked, String> {
        let limit = self.settings.memory_limit_gb;
        let model = match self.app.chosen_model(limit) {
            Some(chosen) => Some(chosen.to_string()),
            None => mesh_tray::model_selection::local_model(limit)?,
        };
        let Some(model) = model else {
            let short = !self.available_models.is_empty();
            return Ok((None, short.then_some(Hold::Memory)));
        };
        if self.models_folder_is_gone() {
            return Ok((None, Some(Hold::Folder)));
        }
        Ok(match mesh_tray::model_fetch::missing_space(&model) {
            Some(gb) => (None, Some(Hold::Disk(model, gb))),
            None if mesh_tray::model_fetch::to_download(&model)
                && mesh_tray::data_limit::on_this_connection() =>
            {
                (None, Some(Hold::DataLimit(model)))
            }
            None => (Some(model), None),
        })
    }

    fn models_folder_is_gone(&self) -> bool {
        let folder = self.settings.models_folder.as_ref();
        folder.is_some_and(|folder| !folder.is_dir())
    }

    /// Start the engine again once there is room for a model, when that does not
    /// interrupt an answer.
    fn share_once_there_is_room(&mut self, pick: impl FnOnce(&Self) -> Result<Picked, String>) {
        let waits = matches!(
            self.hold,
            Some(Hold::Memory | Hold::Disk(..) | Hold::DataLimit(_) | Hold::Folder)
        );
        if !self.settled() || !waits || self.next_room > Instant::now() {
            return;
        }
        self.next_room = Instant::now() + ROOM_LOOK;
        match pick(self) {
            Ok((None, hold)) => self.hold = hold,
            Ok(_) if self.idle() => {
                eprintln!("There is room for a model now, starting to share");
                self.queue_settings(self.settings.clone());
            }
            _ => {}
        }
    }

    /// The engine gives up on its model when Hugging Face does not answer, as at
    /// a sign-in before the network is up. Start it again when there is an
    /// answer, and when that does not interrupt one of ours.
    fn fetch_again(&mut self) {
        // One status that did not come says nothing about the model.
        if !self.settled() {
            return;
        }
        use status::Stage;
        let stage = status::stage(&self.snapshot);
        // Not while it is being fetched or loaded: that may fail again.
        if stage == Stage::Ready {
            self.fetches = 0;
        }
        let failed = matches!(stage, Stage::NotFetched | Stage::NotLoaded);
        if self.spawned_model.is_none() || !failed {
            self.next_fetch = None;
            self.fetch_by = None;
            return;
        }
        if stage == Stage::NotLoaded {
            // Another program may hold the memory it needs, for now.
            let wait = restart_delay(self.fetches + 1);
            let at = *self.next_fetch.get_or_insert(Instant::now() + wait);
            if at <= Instant::now() && self.idle() {
                eprintln!("Trying to load the model again");
                self.start_model_again();
            }
            return;
        }
        let answers = self
            .fetch_look
            .take_if(|look| look.is_finished())
            .is_some_and(|look| look.join().unwrap_or(false));
        let now = Instant::now();
        let anyway = now >= *self.fetch_by.get_or_insert(now + FETCH_ANYWAY);
        if (answers || anyway) && self.idle() {
            eprintln!("Trying to get the model again, Hugging Face answers: {answers}");
            self.start_model_again();
            return;
        }
        let wait = match self.fetches {
            0 => Duration::ZERO,
            n => restart_delay(n),
        };
        let at = *self.next_fetch.get_or_insert(Instant::now() + wait);
        if self.fetch_look.is_none() && at <= Instant::now() {
            self.next_fetch = Some(Instant::now() + FETCH_LOOK);
            self.fetch_look = Some(std::thread::spawn(mesh_tray::model_fetch::reachable));
        }
    }

    fn start_model_again(&mut self) {
        self.fetches += 1;
        self.next_fetch = None;
        self.fetch_by = None;
        self.queue_settings(self.settings.clone());
    }

    /// Rules are launcher state only; saving them never restarts by itself.
    fn change_share_rules(&mut self, id: &str) {
        let current = self.settings.share_rules.clone();
        if let Some(rules) = self.share.click(id, &current) {
            let mut next = self.settings.clone();
            next.share_rules = rules.clone();
            match next.save(&self.root) {
                Ok(()) => {
                    self.settings = next;
                    if let Some(p) = self.pending_settings.as_mut() {
                        p.share_rules = rules;
                    }
                }
                Err(e) => self.action_error = Some(e),
            }
        }
        let rules = self.settings.share_rules.clone();
        self.share.reset(&rules);
    }

    fn toggle_compute(&mut self) {
        // muda auto-toggles the check before dispatch; queue first, then
        // render the requested state with its transition label.
        let (sharing, busy) = self.compute_view();
        // A first start can be downloading for minutes: sharing can be turned
        // off meanwhile, like a pause does.
        if !busy || (sharing && self.starting()) {
            let mut next = self.settings.clone();
            next.share_compute = !next.share_compute;
            self.queue_settings(next);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod desktop {
    use super::*;
    use winit::application::ApplicationHandler;
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    impl ApplicationHandler for App {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.ui.is_none() {
                if let Err(e) = self.build() {
                    eprintln!("Cannot create Mesh tray: {e}");
                    event_loop.exit();
                }
            }
        }
        fn window_event(
            &mut self,
            _: &ActiveEventLoop,
            _: winit::window::WindowId,
            _: winit::event::WindowEvent,
        ) {
        }
        fn new_events(&mut self, event_loop: &ActiveEventLoop, _: winit::event::StartCause) {
            if self.ui.is_none() {
                return;
            }
            #[cfg(windows)]
            if mesh_tray::session_end::ending() && !self.quitting() {
                self.quit();
            }
            self.tick();
            if self.exit {
                event_loop.exit();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(100),
            ));
        }
    }
    pub fn run(mut app: App) -> Result<(), String> {
        let mut builder = EventLoop::builder();
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory);
        }
        let event_loop = builder.build().map_err(|e| e.to_string())?;
        event_loop.run_app(&mut app).map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "linux")]
mod desktop {
    use super::*;
    use gtk::prelude::*;
    fn tray_host_available() -> bool {
        let Ok(connection) = zbus::blocking::Connection::session() else {
            return false;
        };
        let Ok(proxy) = zbus::blocking::fdo::DBusProxy::new(&connection) else {
            return false;
        };
        let Ok(name) = zbus::names::BusName::try_from("org.kde.StatusNotifierWatcher") else {
            return false;
        };
        proxy.name_has_owner(name).unwrap_or(false)
    }
    pub fn run(mut app: App) -> Result<(), String> {
        gtk::init().map_err(|e| e.to_string())?;
        let fallback = !tray_host_available();
        app.build()?;
        let app = std::rc::Rc::new(std::cell::RefCell::new(app));
        let fallback_status = gtk::Label::new(Some("Mesh · Getting ready…"));
        // GNOME without an extension must never leave an invisible daemon.
        let window = if fallback {
            let window = gtk::Window::new(gtk::WindowType::Toplevel);
            window.set_title("Mesh");
            window.set_default_size(320, 180);
            let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
            content.set_border_width(24);
            content.add(&fallback_status);
            for (label, route) in [("Open Chat", Some("/chat")), ("Quit Mesh", None)] {
                let button = gtk::Button::with_label(label);
                let app = app.clone();
                button.connect_clicked(move |_| {
                    let Ok(mut app) = app.try_borrow_mut() else {
                        return;
                    };
                    if let Some(path) = route {
                        app.open(path);
                    } else {
                        app.quit();
                    }
                });
                content.add(&button);
            }
            for (label, action) in [
                ("Public", "public"),
                ("Private", "private"),
                ("Invite someone to your mesh", "invite"),
                ("Join with an invite", "join"),
                ("Reset settings…", "reset"),
            ] {
                let button = gtk::Button::with_label(label);
                let app = app.clone();
                button.connect_clicked(move |_| {
                    let Ok(mut app) = app.try_borrow_mut() else {
                        return;
                    };
                    match action {
                        "public" => app.change_mode(settings::Connection::Automatic),
                        "private" => {
                            app.change_mode(settings::Connection::Private { invite: None })
                        }
                        "invite" => app.invite(),
                        "join" => app.join(),
                        "reset" => app.reset_settings(),
                        _ => {}
                    }
                });
                content.add(&button);
            }
            window.add(&content);
            let closing = app.clone();
            window.connect_delete_event(move |_, _| {
                if let Ok(mut app) = closing.try_borrow_mut() {
                    app.quit();
                }
                gtk::glib::Propagation::Stop
            });
            window.show_all();
            Some(window)
        } else {
            None
        };
        gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
            let _ = &window;
            let Ok(mut app) = app.try_borrow_mut() else {
                return gtk::glib::ControlFlow::Continue;
            };
            app.tick();
            if fallback {
                let text = if let Some(error) = &app.error {
                    format!("Mesh needs attention: {error}")
                } else if app.stopping.is_some() {
                    "Mesh · Applying change…".into()
                } else if app.snapshot.running {
                    "Mesh · Running".into()
                } else {
                    "Mesh · Getting ready…".into()
                };
                fallback_status.set_text(&text);
                fallback_status.set_line_wrap(true);
            }
            if app.exit {
                gtk::main_quit();
                gtk::glib::ControlFlow::Break
            } else {
                gtk::glib::ControlFlow::Continue
            }
        });
        gtk::main();
        Ok(())
    }
}

/// Redirect before creating any threads. Native and Rust output share the
/// existing log; no second credential unlock or process is involved.
#[cfg(unix)]
fn capture_logs(root: &std::path::Path) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(root.join("mesh.log"))
        .map_err(|e| e.to_string())?;
    for fd in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        if unsafe { libc::dup2(log.as_raw_fd(), fd) } == -1 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

/// Without a console there is nowhere to print, so the tray's own messages and
/// the engine's (it inherits these) go to mesh.log.
#[cfg(windows)]
fn capture_logs(root: &std::path::Path) -> Result<(), String> {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("mesh.log"))
        .map_err(|e| e.to_string())?;
    for stream in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let handle = log.try_clone().map_err(|e| e.to_string())?;
        // SAFETY: a live file handle, given away for the life of the process.
        if unsafe { SetStdHandle(stream, handle.into_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

/// One short menu-bar line; detail lives in the panel and tooltip.
fn menu_line(status: &str, error: bool) -> String {
    if error {
        return "Needs attention · open Settings".into();
    }
    let s = status.trim_end_matches('…');
    if s.chars().count() <= 28 {
        status.into()
    } else {
        format!("{}…", s.chars().take(27).collect::<String>())
    }
}

fn main() {
    let result = (|| {
        // The engine invokes its built-in blobstore through current_exe().
        // Dispatch before profile locking or UI setup; this is not another node.
        let args: Vec<String> = std::env::args().skip(1).collect();
        // Wallet providers are installed executables, never tray re-execs.
        if let ["--log-format", "json", "--plugin", name @ "blobstore"] = args
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            return tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?
                .block_on(mesh_llm_sdk::plugin::run_plugin_process(
                    (*name).into(),
                    Vec::new(),
                ))
                .map_err(|e| format!("{e:#}"));
        }
        // The engine runs as a child of the tray; see lifecycle.rs.
        if args == [lifecycle::ENGINE_ARG] {
            return lifecycle::run_engine_process();
        }
        if args == [QUIT_ARG] {
            return quit_open_mesh(&settings::data_root()?, QUIT_PATIENCE);
        }
        if args == [CLEAN_ARG] {
            mesh_tray::engine_runtime::remove_ours(&settings::data_root()?);
            return Ok(());
        }
        let at_login = args == [login::ARG];
        if !args.is_empty() && !at_login {
            return Err("Unsupported Mesh app arguments".into());
        }
        let root = settings::data_root()?;
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        // Opened twice, often because Windows hides new tray icons: show the one
        // that is running.
        let Some(_profile_lock) = take_profile(&root)? else {
            return if at_login {
                Ok(())
            } else {
                mesh_tray::panel_ipc::send(&root, "panel")
            };
        };
        // Clicks from a panel that outlived the last tray are not for this one.
        mesh_tray::panel_ipc::take_commands(&root);
        // Process environment is configured before App creates any threads.
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        opened_alone(&exe)?;
        let exe_dir = exe.parent().ok_or("Cannot locate app executable")?;
        // macOS: inside the .app bundle. Windows: beside mesh-tray.exe.
        let runtimes = if cfg!(windows) {
            exe_dir.join("native-runtimes")
        } else {
            exe_dir.join("../Resources/engine/native-runtimes")
        };
        if runtimes.is_dir() {
            std::env::set_var("MESH_LLM_NATIVE_RUNTIME_BUNDLE_DIR", runtimes);
        }
        capture_logs(&root)?;
        let settings = settings::Settings::load(&root)?;
        let mut app = App::new(root, settings);
        app.at_login = at_login;
        #[cfg(windows)]
        mesh_tray::session_end::watch();
        desktop::run(app)
    })();
    if let Err(error) = result {
        eprintln!("{}{error}", mesh_tray::startup_log::LAST_WORDS);
        // Without a console that line goes nowhere. The engine and its plugins
        // are started with other arguments, and the tray speaks for them.
        let app = std::env::args().skip(1).all(|arg| arg == login::ARG);
        if cfg!(windows) && app {
            native::notice("Mesh could not start", &error);
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod transaction_tests {
    #[cfg(target_os = "macos")]
    use crate::portable_test as portable;
    #[cfg(target_os = "macos")]
    #[test]
    fn portable_adapter_api_compiles_without_launching_dialogs() {
        // Clipboard access is the one API that cannot be checked here: the
        // portable adapter's implementation is GTK, gated to Linux.
        let _ = portable::notice;
        let _ = portable::confirm;
        // prompt_card is GTK on the platform this adapter ships on, so it is
        // gated out here; notice and confirm are the portable pair.
    }
    use super::*;
    fn app(root: &std::path::Path) -> App {
        let mut settings = settings::Settings::default();
        // What this machine is doing must not decide a test.
        settings.share_rules.yield_games = false;
        settings.share_rules.yield_battery = false;
        App::new(root.into(), settings)
    }
    #[test]
    fn unexpected_exits_keep_retrying_slower_and_quit_cancels_it() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, done) = Engine::fixture();
        app.child = Some(engine);
        done.send(Ok(())).unwrap();
        app.tick();
        assert_eq!(app.restarts, 1);
        assert_eq!(app.error.as_deref(), Some("Mesh stopped, restarting…"));
        assert!(app.restart_at.is_some_and(|at| at > Instant::now()));
        app.quit();
        assert!(app.restart_at.is_none());
        assert!(app.exit);

        app.exit = false;
        let (engine, _stop, done) = Engine::fixture();
        app.child = Some(engine);
        done.send(Ok(())).unwrap();
        app.tick();
        assert!(app
            .restart_at
            .is_some_and(|at| at > Instant::now() + Duration::from_secs(50)));
        assert!(app
            .error
            .as_deref()
            .unwrap()
            .contains("Trying again in 1 min"));
    }

    #[cfg(windows)]
    #[test]
    fn a_program_opened_inside_its_zip_file_says_so() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("mesh-tray.exe");
        let error = opened_alone(&exe).unwrap_err();
        assert!(error.contains("zip file"), "{error}");
        std::fs::write(folder.path().join("mesh-panel.exe"), "").unwrap();
        assert_eq!(opened_alone(&exe), Ok(()));
    }

    #[test]
    fn restarts_back_off_and_never_give_up() {
        assert_eq!(restart_delay(0), POLL);
        assert_eq!(restart_delay(1), Duration::from_secs(60));
        assert_eq!(restart_delay(2), Duration::from_secs(300));
        assert_eq!(restart_delay(9), Duration::from_secs(900));
    }

    /// An engine answers before its model is loaded. One that a driver ends
    /// while it loads, every time, must not start again every few seconds.
    #[test]
    fn an_engine_that_came_up_and_stopped_again_waits_longer_each_time() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        for failures in 1..=3 {
            app.up_since = None;
            app.note_running();
            app.retry_later();
            assert_eq!(app.restarts, failures);
        }
        assert_eq!(failures_in_a_row(3, STABLE - POLL), 3);
        assert_eq!(failures_in_a_row(3, STABLE), 0);
    }

    #[test]
    fn a_failed_download_says_what_to_check_and_when_it_is_tried_again() {
        assert_eq!(
            stopped_text("exit code: 1", true, POLL),
            "Could not download the engine files. Check your connection and disk space. Trying again in a few seconds."
        );
        let later = stopped_text("exit code: 1", true, restart_delay(1));
        assert!(later.contains("Check your connection") && later.ends_with("in 1 min."));
        assert_eq!(
            stopped_text("exit code: 1", false, restart_delay(2)),
            "Mesh exited (exit code: 1). Trying again in 5 min. Open Chat shows startup details."
        );
    }

    #[test]
    fn a_refused_price_is_logged_once_and_an_engine_without_payments_is_left_alone() {
        use mesh_tray::payments::Error::{Transport, Unavailable};
        let mut refusals = PriceRefusals::default();
        assert_eq!(refusals.note(7, Unavailable), (true, true));
        // One reason after another is still one line each.
        assert_eq!(refusals.note(7, Transport), (true, true));
        for _ in 3..PRICE_TRIES {
            assert_eq!(refusals.note(7, Unavailable), (false, true));
        }
        assert_eq!(refusals.note(7, Unavailable), (false, false));
        // Anything else can pass, and the next engine starts afresh.
        assert_eq!(refusals.note(7, Transport), (false, true));
        assert_eq!(refusals.note(8, Unavailable), (true, true));
    }

    #[test]
    fn only_what_is_in_the_way_is_looked_at_again_soon_and_has_its_own_advice() {
        let taken = port_in_the_way(3232, std::io::ErrorKind::AddrInUse);
        let taken = retried(&taken, IN_THE_WAY);
        assert!(taken.ends_with("unchanged. Trying again in a few seconds."));
        let taken = way_out(&taken).unwrap();
        assert!(taken.contains("another port") && taken.contains("Close the program"));
        // Nothing to close when Windows itself keeps the port.
        let kept = port_in_the_way(3232, std::io::ErrorKind::PermissionDenied);
        assert!(
            kept.starts_with("Port 3232 can't be used on this "),
            "{kept}"
        );
        let kept = way_out(&retried(&kept, IN_THE_WAY)).unwrap();
        assert!(kept.contains("another port") && !kept.contains("Close"));
        assert_eq!(way_out("Mesh exited (exit code: 1)."), None);
        assert_eq!(way_out(mesh_tray::engine_runtime::FAILED), None);
    }

    #[test]
    fn an_interrupted_reset_waits_for_a_click_instead_of_trying_again() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        std::fs::write(root.path().join("private-reset-pending"), "").unwrap();
        app.start();
        assert!(app.child.is_none() && app.restart_at.is_none());
        let error = app.error.as_deref().unwrap();
        assert!(error.ends_with("Choose Reset settings."));
    }

    #[test]
    fn a_start_that_failed_says_when_it_is_tried_again() {
        assert_eq!(
            retried("Port 3232 is already in use.", restart_delay(1)),
            "Port 3232 is already in use. Trying again in 1 min."
        );
        assert_eq!(
            retried("Access is denied (os error 5)", POLL),
            "Access is denied (os error 5). Trying again in a few seconds."
        );
    }

    #[test]
    fn delayed_retry_reports_spawn_failure_without_starting_a_runtime() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        // The occupied port makes spawn fail before profile/credential access.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        app.settings.console_port = listener.local_addr().unwrap().port();
        app.restarts = 1;
        app.restart_at = Some(Instant::now());
        app.tick();
        assert!(app.child.is_none());
        assert!(app.error.as_deref().unwrap().contains("already in use"));
        // The port may be free soon, and nothing failed.
        assert_eq!(app.restarts, 1);
        let wait = app.restart_at.unwrap() - Instant::now();
        assert!(wait > POLL && wait <= IN_THE_WAY);
        app.tick();
        assert!(app.child.is_none());
    }

    #[test]
    fn compute_toggle_stops_owned_engine_and_preserves_mesh_until_exit() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.accept_seed("selected-mesh").unwrap();
        app.settings.save(root.path()).unwrap();
        let (engine, mut stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.toggle_compute();
        assert_eq!(stop.try_recv(), Ok(()));
        assert!(app.settings.share_compute);
        assert!(settings::Settings::load(root.path()).unwrap().share_compute);
        let pending = app.pending_settings.as_ref().unwrap();
        assert!(!pending.share_compute);
        assert_eq!(pending.connection, app.settings.connection);
        app.toggle_compute();
        assert!(!app.pending_settings.as_ref().unwrap().share_compute);
    }

    #[test]
    fn failed_save_leaves_current_memory_and_disk_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        std::fs::create_dir(root.path().join("launcher.json")).unwrap();
        let mut candidate = app.settings.clone();
        candidate.accept_seed("a-pasted-invite").unwrap();
        app.pending_settings = Some(candidate);
        app.apply_pending();
        assert!(app.settings.joins().is_empty());
        assert!(app.child.is_none());
        assert!(app.error.as_ref().unwrap().contains("save"));
        assert!(app.pending_settings.is_none());
    }
    #[test]
    fn startup_failure_keeps_the_committed_choice_and_never_rejoins_the_old_mesh() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.accept_seed("their-invite").unwrap();
        app.settings.save(root.path()).unwrap();
        // Deterministic occupied-port failure, never start a Mesh process.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        app.settings.console_port = listener.local_addr().unwrap().port();
        app.settings.api_port = if app.settings.console_port == 9447 {
            9448
        } else {
            9447
        };
        // Leaving for Public is committed before the runtime is asked to
        // start; a failed start must not put the old Mesh back.
        let next = mesh_tray::reset::switching_to(&app.settings, settings::Connection::Automatic);
        app.pending_settings = Some(next);
        app.apply_pending();
        assert!(app.child.is_none());
        assert!(app.error.is_some());
        assert!(app.settings.joins().is_empty());
        assert!(settings::Settings::load(root.path())
            .unwrap()
            .joins()
            .is_empty());
        app.start();
        assert!(app.settings.joins().is_empty());
    }

    #[test]
    fn a_plain_restart_does_not_need_to_save_the_settings_again() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        // Nothing can be saved here, and the port in use keeps an engine from
        // starting.
        std::fs::create_dir(root.path().join("launcher.json")).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        app.settings.console_port = listener.local_addr().unwrap().port();
        app.pending_settings = Some(app.settings.clone());
        app.apply_pending();
        assert!(!app.error.as_ref().unwrap().contains("save"));
        assert!(app.restart_at.is_some(), "it is tried again");
    }

    fn exited_child() -> Engine {
        let (engine, _, finished) = Engine::fixture();
        finished.send(Ok(())).unwrap();
        engine
    }

    #[test]
    fn child_exit_clears_startup_deadline_and_preserves_the_exit_error() {
        for startup_age in [Duration::ZERO, Duration::from_secs(181)] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            app.polling = true; // Exercise tick without issuing status requests.
            app.restarts = 3; // Later retries keep the exit details visible.
            app.child = Some(exited_child());
            app.started = Some(Instant::now() - startup_age);
            app.snapshot.running = true;

            app.tick();

            assert!(app.child.is_none());
            assert!(app.started.is_none());
            assert!(!app.snapshot.running);
            let error = app.error.clone().unwrap();
            assert!(error.starts_with("Mesh exited ("));
            assert!(error.contains("Trying again in 15 min"));
            app.tick();
            assert_eq!(app.error.as_deref(), Some(error.as_str()));
        }
    }

    #[test]
    fn expected_exit_does_not_report_an_expired_startup_deadline() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.polling = true;
        app.child = Some(exited_child());
        app.started = Some(Instant::now() - Duration::from_secs(181));
        app.stopping = Some(Instant::now());

        app.tick();

        assert!(app.child.is_none());
        assert!(app.started.is_none());
        assert!(app.stopping.is_none());
        assert!(app.exit);
        assert!(app.error.is_none());
    }

    /// Settings that have to be saved, unlike those of a plain restart.
    fn changed(app: &App) -> settings::Settings {
        let mut next = app.settings.clone();
        next.share_compute = !next.share_compute;
        next
    }

    #[test]
    fn failed_save_after_exit_is_not_overwritten_by_the_old_startup_deadline() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.polling = true;
        app.child = Some(exited_child());
        app.started = Some(Instant::now() - Duration::from_secs(181));
        app.stopping = Some(Instant::now());
        app.pending_settings = Some(changed(&app));
        // Fail before start() so this regression test cannot launch a Mesh engine.
        std::fs::create_dir(root.path().join("launcher.json")).unwrap();

        app.tick();

        assert!(app.child.is_none());
        assert!(app.started.is_none());
        assert!(app.stopping.is_none());
        assert!(app.pending_settings.is_none());
        assert!(!app.exit);
        assert!(app
            .error
            .as_deref()
            .unwrap()
            .starts_with("Could not save connection or finish reset:"));
    }

    #[test]
    fn a_start_is_not_shown_as_a_change_being_applied() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.started = Some(Instant::now());
        app.publish_state();
        let state = app.published.clone().unwrap();
        assert!(state.busy && state.starting);
        app.pending_settings = Some(app.settings.clone());
        app.publish_state();
        let state = app.published.clone().unwrap();
        assert!(state.busy && !state.starting);
    }

    #[test]
    fn multiline_warning_keeps_header_short() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.error = Some("Mesh is still stopping…\nWaiting for the owned engine to exit.".into());
        assert_eq!(app.status_line(), "Mesh is still stopping…");
    }

    #[test]
    fn slow_start_waits_for_keychain_without_stopping_or_erroring() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.polling = true;
        let (engine, _requested, _finished) = Engine::fixture();
        let pid = engine.id();
        app.child = Some(engine);
        app.started = Some(Instant::now());

        app.tick();
        let fresh_start_pending = app.started.is_some() && app.error.is_none();
        app.started = Some(Instant::now() - Duration::from_secs(181));
        app.tick();
        let retained_pid = app.child.as_ref().map(Engine::id);
        // Completion is controlled by the test, not an OS child.
        let mut child = app.child.take().unwrap();
        let still_alive = child.try_wait().unwrap().is_none();

        assert!(fresh_start_pending);
        assert_eq!(retained_pid, Some(pid));
        assert!(still_alive);
        assert!(app.error.is_none());
        assert_eq!(
            app.status_line().contains("keychain"),
            cfg!(target_os = "macos")
        );
    }

    #[test]
    fn a_mesh_opened_again_waits_for_the_one_that_quits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let publish = |quitting| {
            let state = mesh_tray::panel_ipc::State {
                tray_pid: std::process::id(),
                quitting,
                ..Default::default()
            };
            mesh_tray::panel_ipc::write_state(root, &state).unwrap();
        };
        let lock = identity::lock_profile(root).unwrap();
        publish(false);
        assert!(take_profile(root).unwrap().is_none(), "one Mesh is enough");
        publish(true);
        let engine_stops = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(lock);
        });
        assert!(take_profile(root).unwrap().is_some());
        engine_stops.join().unwrap();
    }

    #[test]
    fn sharing_can_be_turned_off_while_mesh_starts() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, mut stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.started = Some(Instant::now());
        app.settings.share_compute = false;
        app.toggle_compute();
        assert!(stop.try_recv().is_err(), "turned on, once it has started");
        assert!(!app.quitting());

        app.settings.share_compute = true;
        app.toggle_compute();
        assert_eq!(stop.try_recv(), Ok(()));
        assert!(!app.pending_settings.as_ref().unwrap().share_compute);
        assert!(!app.quitting(), "it starts again without sharing");
        app.quit();
        assert!(app.quitting());
    }

    #[test]
    fn our_engine_leaves_when_another_shares_as_the_same_node() {
        let look = |found: bool| {
            let look = std::thread::spawn(move || found);
            while !look.is_finished() {
                std::thread::yield_now();
            }
            Some(look)
        };
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, mut stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.snapshot.running = true;
        for (found, serves) in [(false, true), (true, false)] {
            app.serves = serves;
            app.other_engine = look(found);
            app.give_way();
            assert!(app.other_engine.is_none() && stop.try_recv().is_err());
        }
        app.serves = true;
        app.other_engine = look(true);
        app.give_way();
        assert_eq!(stop.try_recv(), Ok(()));
        assert!(!app.quitting(), "it goes on as a client");

        // It shares again once the other one has stopped, but not in the middle
        // of an answer.
        let (engine, mut stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.pending_settings = None;
        app.stopping = None;
        app.serves = false;
        app.hold = Some(Hold::Elsewhere);
        assert_eq!(app.status_line(), "Another Mesh shares already");
        app.share_once_there_is_room(|_| unreachable!("room is not what it waits for"));
        for (found, active) in [(true, 0), (false, 1), (false, 0)] {
            app.snapshot.activity = Some(status::Activity {
                active,
                ..Default::default()
            });
            app.other_engine = look(found);
            app.give_way();
            assert_eq!(stop.try_recv().is_ok(), !found && active == 0);
        }
    }

    #[test]
    fn a_pause_leaves_an_engine_that_shares_nothing_alone() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.spawned_share = true;
        app.hold = Some(Hold::Memory);
        app.settings.share_compute = false;
        app.follow_share_rules(|_| unreachable!("it is paused"));
        assert!(!app.spawned_share && app.hold.is_none());

        // No model fits once the pause is over: the same client goes on.
        app.settings.share_compute = true;
        app.follow_share_rules(|_| Ok((None, Some(Hold::Memory))));
        assert!(app.spawned_share && app.hold == Some(Hold::Memory));
        assert!(app.pending_settings.is_none());

        // One fits: not in the middle of an answer.
        app.spawned_share = false;
        for active in [1, 0] {
            app.snapshot.activity = Some(status::Activity {
                active,
                ..Default::default()
            });
            app.follow_share_rules(|_| Ok((Some("a model".into()), None)));
            assert_eq!(app.pending_settings.is_some(), active == 0);
        }
    }

    #[test]
    fn a_model_that_did_not_load_is_tried_again_ever_slower() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.spawned_model = Some(mesh_tray::model_selection::SMALL.into());
        app.snapshot.running = true;
        app.snapshot.node_state = "standby".into();
        app.snapshot.serving_models = vec!["m".into()];
        app.snapshot.model_error = Some("out of memory".into());
        for tries in 0..3 {
            app.fetch_again();
            assert!(app.pending_settings.is_none(), "not at once");
            let wait = app.next_fetch.unwrap() - Instant::now();
            assert!(wait > restart_delay(tries) && wait <= restart_delay(tries + 1));
            app.next_fetch = Some(Instant::now());
            app.fetch_again();
            assert!(app.pending_settings.take().is_some());
            app.stopping = None;
            // It loads again before it can fail again.
            app.snapshot.model_error = None;
            app.fetch_again();
            assert_eq!(app.fetches, tries + 1);
            app.snapshot.model_error = Some("out of memory".into());
        }
        app.snapshot.model_error = None;
        app.snapshot.node_state = "serving".into();
        app.fetch_again();
        assert_eq!(app.fetches, 0);
    }

    #[test]
    fn the_installer_waits_for_the_open_mesh_to_quit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        // Nothing open, and nothing created to find that out.
        quit_open_mesh(&root, Duration::ZERO).unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);

        let lock = identity::lock_profile(&root).unwrap();
        assert!(quit_open_mesh(&root, Duration::ZERO).is_err());
        assert_eq!(mesh_tray::panel_ipc::take_commands(&root), ["quit"]);

        let asked = root.clone();
        let tray = std::thread::spawn(move || {
            while mesh_tray::panel_ipc::take_commands(&asked) != ["quit"] {
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(lock);
        });
        quit_open_mesh(&root, Duration::from_secs(20)).unwrap();
        tray.join().unwrap();
        assert!(identity::lock_profile(&root).is_ok());
    }

    #[test]
    fn a_pause_does_not_wait_for_the_model_to_load() {
        for starting in [true, false] {
            assert!(out_of_step(true, false, false, starting));
            assert_eq!(out_of_step(false, true, false, starting), !starting);
            assert_eq!(out_of_step(true, true, true, starting), !starting);
            assert!(!out_of_step(true, true, false, starting));
            assert!(!out_of_step(false, false, false, starting));
        }
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.started = Some(Instant::now());
        app.spawned_share = true;
        app.serves = true;
        app.spawned_model = None;
        // As a rule that says stop does, through `effective_share`.
        app.settings.share_compute = false;
        app.follow_share_rules(App::pick);
        assert!(app.stopping.is_some() && app.pending_settings.is_some());
    }

    #[test]
    fn models_declared_in_the_engine_config_do_not_restart_it_forever() {
        for config_models in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let (engine, _stop, _done) = Engine::fixture();
            app.child = Some(engine);
            app.spawned_share = true;
            app.spawned_model = None;
            app.config_models = config_models;
            app.app.model = Some(mesh_tray::model_selection::SMALL.into());
            app.follow_share_rules(App::pick);
            // The choice only counts where that model fits.
            let differs = app.app.chosen_model(None).is_some();
            assert_eq!(app.pending_settings.is_some(), differs && !config_models);
        }
    }

    #[test]
    fn an_engine_that_crashes_while_stopping_still_lets_go() {
        let crashed = |how: &str| {
            let (engine, _stop, done) = Engine::fixture();
            done.send(Err(format!("{how} (exit code: 0xc0000005)")))
                .unwrap();
            Some(engine)
        };
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.polling = true;
        for how in [lifecycle::STOPPED_WITH, lifecycle::EXITED] {
            app.exit = false;
            app.child = crashed(how);
            app.stopping = Some(Instant::now());
            app.tick();
            assert!(app.exit, "Quit quits");
        }

        app.exit = false;
        app.child = crashed(lifecycle::STOPPED_WITH);
        app.stopping = Some(Instant::now());
        app.pending_settings = Some(changed(&app));
        // Force save failure so this cannot launch an engine.
        std::fs::create_dir(root.path().join("launcher.json")).unwrap();
        app.tick();
        assert!(app.error.as_deref().unwrap().contains("Could not save"));

        // A reset still needs proof of a clean stop.
        app.child = crashed(lifecycle::EXITED);
        app.stopping = Some(Instant::now());
        app.pending_settings = Some(app.settings.clone());
        app.retire_private = true;
        app.tick();
        assert!(app.error.as_deref().unwrap().contains("not verified"));
    }

    #[test]
    fn a_model_that_could_not_be_fetched_is_tried_again_once_it_can_be() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.spawned_model = Some(mesh_tray::model_selection::SMALL.into());
        app.snapshot.running = true;
        app.snapshot.node_state = "standby".into();
        assert!(app.status_line().starts_with("Getting Qwen3.5 4B"));
        app.fetch_again();
        assert!(app.next_fetch.is_none(), "it is being fetched");

        app.snapshot.model_error = Some("Fetch Hugging Face repo".into());
        assert_eq!(app.status_line(), "Could not get Qwen3.5 4B");
        let hint = app.waiting_and_hint().unwrap();
        assert!(hint.ends_with("Mesh keeps trying."), "{hint}");
        let answers = |yes| {
            let look = std::thread::spawn(move || yes);
            while !look.is_finished() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Some(look)
        };
        // Without an answer the engine is left alone, and so is it while it
        // works for someone.
        for (yes, active) in [(false, 0), (true, 1)] {
            app.next_fetch = Some(Instant::now() + FETCH_LOOK);
            app.fetch_look = answers(yes);
            app.snapshot.activity = Some(status::Activity {
                active,
                ..Default::default()
            });
            app.fetch_again();
            assert!(app.pending_settings.is_none());
            assert!(app.fetch_look.is_none(), "asked again later");
        }
        // Nor does a status that did not come once start the wait again.
        let next = app.next_fetch;
        app.snapshot.running = false;
        app.fetch_again();
        app.snapshot.running = true;
        assert!(next.is_some() && app.next_fetch == next);
        app.snapshot.activity = None;
        app.fetch_look = answers(true);
        app.fetch_again();
        assert!(app.pending_settings.is_some());

        // This app may be wrong about it, so not for ever.
        app.pending_settings = None;
        app.stopping = None;
        app.fetches = 0;
        app.fetch_by = Some(Instant::now());
        app.fetch_again();
        assert!(app.pending_settings.is_some());

        // It failed all the same, as with a full disk: slower each time.
        app.pending_settings = None;
        app.stopping = None;
        app.fetch_again();
        assert!(app.fetch_look.is_none());
        let wait = app.next_fetch.unwrap() - Instant::now();
        assert!(wait > FETCH_LOOK && wait <= restart_delay(1));
        app.snapshot.node_state = "serving".into();
        app.fetch_again();
        assert_eq!((app.fetches, app.next_fetch), (0, None));
    }

    #[test]
    fn this_pc_stays_awake_for_a_download_and_an_answer_only() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.spawned_share = true;
        assert_eq!(app.at_work(), None);
        let files = mesh_tray::engine_runtime::progress_file(root.path());
        std::fs::write(&files, r#"{"runtime":"cuda","percent":7}"#).unwrap();
        assert_eq!(app.at_work().unwrap(), "Getting NVIDIA support, 7%");

        app.snapshot.running = true;
        app.snapshot.node_state = "standby".into();
        app.spawned_model = Some(mesh_tray::model_selection::SMALL.into());
        assert!(app.at_work().unwrap().starts_with("Getting Qwen3.5 4B"));
        app.snapshot.by_hand = true;
        assert_eq!(app.at_work(), None, "unloaded by hand");
        assert_eq!(app.waiting(), None);
        app.snapshot.by_hand = false;
        app.snapshot.serving_models = vec!["m".into()];
        assert_eq!(app.at_work().unwrap(), "Loading Qwen3.5 4B…");
        app.snapshot.model_error = Some("out of memory".into());
        assert_eq!(app.at_work(), None, "it gave up");

        app.snapshot.model_error = None;
        app.snapshot.node_state = "serving".into();
        assert_eq!(app.at_work(), None, "nobody asks for anything");
        app.snapshot.activity = Some(status::Activity {
            active: 1,
            ..Default::default()
        });
        assert!(app.at_work().is_some());

        app.snapshot = status::Snapshot {
            running: true,
            ..Default::default()
        };
        app.spawned_model = None;
        app.hold = Some(Hold::Memory);
        assert!(app.waiting().is_some() && app.at_work().is_none());
    }

    #[test]
    fn one_late_answer_does_not_say_that_nothing_is_shared() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.polling = true; // Exercise tick without issuing status requests.
        let (engine, _stop, _done) = Engine::fixture();
        let pid = engine.id();
        app.child = Some(engine);
        // What this PC could share must not decide a test.
        app.settings.share_compute = false;
        let (answers, rx) = std::sync::mpsc::channel();
        app.rx = rx;
        let shared = status::Snapshot {
            running: true,
            pid: Some(pid),
            node_state: "serving".into(),
            serving_models: vec!["m".into()],
            ..Default::default()
        };
        let answer = |app: &mut App, snapshot: status::Snapshot| {
            answers.send(snapshot).unwrap();
            app.next_poll = Instant::now() + POLL;
            app.tick();
        };
        answer(&mut app, shared.clone());
        let line = app.status_line();
        assert_ne!(line, NO_ANSWER);
        assert!(app.settled());

        for _ in 0..LATE_ANSWERS {
            answer(&mut app, status::Snapshot::default());
            assert_eq!(app.status_line(), line);
            assert_eq!(app.snapshot.serving_models, ["m"]);
            assert!(!app.settled(), "no reason to restart anything");
        }
        answer(&mut app, status::Snapshot::default());
        assert_eq!(app.status_line(), NO_ANSWER);
        assert!(app.waiting_and_hint().unwrap().contains("Restart Mesh"));

        // Back, and one that is late again is one again.
        answer(&mut app, shared);
        assert_eq!(app.status_line(), line);
        answer(&mut app, status::Snapshot::default());
        assert_eq!(app.status_line(), line);
    }

    #[test]
    fn a_pc_stays_on_while_it_shares_unless_the_user_says_no() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.settings.share_compute = true;
        app.snapshot.running = true;
        app.snapshot.node_state = "serving".into();
        app.share.say(Ok(()));
        assert_eq!(
            app.stays_on(),
            mesh_tray::awake::SUPPORTED,
            "from the start"
        );
        app.settings.share_rules.stay_awake = false;
        assert!(!app.stays_on());
        app.change_share_rules("share:awake");
        assert!(app.stays_on());
        app.settings.share_compute = false;
        assert!(!app.stays_on());

        app.settings.share_compute = true;
        app.snapshot.node_state = "client".into();
        assert!(!app.stays_on(), "it shares nothing");
        app.share.say(Err("Paused: outside 10:00–15:00".into()));
        assert!(!app.stays_on(), "it can sleep until then");
        app.share.say(Err(mesh_tray::share_rules::IN_USE.into()));
        assert!(app.stays_on(), "or it sleeps before it starts to share");
    }

    #[test]
    fn a_model_waits_for_memory_and_disk_space() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.snapshot.running = true;
        app.snapshot.node_state = "client".into();
        app.spawned_share = true;
        app.spawned_model = None;

        assert_eq!(app.waiting(), None);
        app.share_once_there_is_room(|_| unreachable!("nothing is missing"));

        app.hold = Some(Hold::Memory);
        assert_eq!(app.status_line(), "Waiting for 6 GB of free memory");
        let small = mesh_tray::model_selection::SMALL;
        let disk = Hold::Disk(small.into(), 3);
        app.next_room = Instant::now();
        app.share_once_there_is_room(|_| Ok((None, Some(disk.clone()))));
        assert!(app.pending_settings.is_none() && app.next_room > Instant::now());
        assert_eq!(app.hold, Some(disk));
        assert_eq!(
            app.waiting_and_hint().unwrap(),
            "Not enough disk space for Qwen3.5 4B. Free 3 GB more. Mesh looks again every minute."
        );
        app.share_once_there_is_room(|_| unreachable!("not every second"));
        // The model that waits is the one that was chosen: nothing to change.
        app.app.model = Some(small.into());
        app.follow_share_rules(App::pick);
        assert!(app.pending_settings.is_none());
        // The choice only counts where that model fits.
        let counts = app.app.chosen_model(None).is_some();
        app.hold = Some(Hold::Disk("another".into(), 3));
        app.follow_share_rules(App::pick);
        assert_eq!(app.pending_settings.take().is_some(), counts);
        app.stopping = None;
        app.hold = Some(Hold::DataLimit(small.into()));
        app.follow_share_rules(App::pick);
        assert!(app.pending_settings.is_none());
        assert_eq!(app.status_line(), "Waiting for an unmetered network");
        assert!(app
            .waiting_and_hint()
            .unwrap()
            .contains("Qwen3.5 4B is not"));

        // Not while this machine waits for an answer from the mesh.
        for active in [1, 0] {
            app.next_room = Instant::now();
            app.snapshot.activity = Some(status::Activity {
                active,
                ..Default::default()
            });
            app.share_once_there_is_room(|_| Ok((Some(small.into()), None)));
            assert_eq!(app.pending_settings.is_some(), active == 0);
        }
    }

    #[test]
    fn only_a_model_this_app_chose_gets_its_price_and_a_failed_push_is_tried_again() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.snapshot.running = true;
        app.snapshot.serving_models = vec!["served".into()];
        // Nobody listens there any more.
        app.settings.console_port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        app.spawned_model = None;
        app.apply_price();
        assert!(app.price_push.is_none() && app.applied_price.is_none());

        app.spawned_model = Some(mesh_tray::model_selection::SMALL.into());
        app.apply_price();
        assert!(app.applied_price.is_some());
        while !app.price_push.as_ref().unwrap().is_finished() {
            std::thread::sleep(Duration::from_millis(20));
        }
        app.apply_price();
        assert!(app.applied_price.is_none() && app.price_push.is_none());
        assert!(app.price_retry.is_some_and(|at| at > Instant::now()));
    }

    #[test]
    fn a_choice_is_not_saved_until_the_owned_child_is_reaped_and_busy_actions_do_not_replace_it() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.save(root.path()).unwrap();
        let (mut other, mut other_stop, _other_done) = Engine::fixture();
        let (engine, mut requested, finished) = Engine::fixture();
        app.child = Some(engine);
        let mut next = app.settings.clone();
        next.accept_seed("their-invite").unwrap();
        app.queue_settings(next);
        assert!(settings::Settings::load(root.path())
            .unwrap()
            .joins()
            .is_empty());
        app.queue_settings(settings::Settings::default());
        assert_eq!(app.pending_settings.as_ref().unwrap().joins().len(), 1);
        assert_eq!(requested.try_recv(), Ok(()));
        assert!(app.child.as_mut().unwrap().try_wait().unwrap().is_none());
        finished.send(Ok(())).unwrap();
        assert!(app.child.as_mut().unwrap().try_wait().unwrap().is_some());
        app.child = None;
        app.stopping = None;
        // Force save failure so this test cannot spawn a runtime after reaping.
        std::fs::remove_file(root.path().join("launcher.json")).unwrap();
        std::fs::create_dir(root.path().join("launcher.json")).unwrap();
        app.apply_pending();
        assert!(app.settings.joins().is_empty());
        assert!(app.child.is_none());
        let alive = other.try_wait().unwrap().is_none();
        assert!(other_stop.try_recv().is_err());
        assert!(alive);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "native_portable.rs"]
mod portable_test;

/// Open the GPUI panel (sibling `mesh-panel` binary). Returns false when one
/// is already open; the caller then asks it to come forward.
fn open_panel() -> bool {
    static PANEL: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);
    let mut panel = PANEL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(child) = panel.as_mut() {
        if matches!(child.try_wait(), Ok(None)) {
            return false;
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        return true;
    };
    let path = exe.with_file_name("mesh-panel");
    match std::process::Command::new(&path)
        .arg(mesh_tray::panel_ipc::FROM_TRAY)
        .spawn()
    {
        Ok(child) => *panel = Some(child),
        Err(e) => native::notice(
            "Could not open the Mesh panel",
            &format!("{}: {e}", path.display()),
        ),
    }
    true
}

#[cfg(test)]
mod panel_action_tests {
    use super::*;
    use mesh_tray::{
        app_config::{AppConfig, FREE, LADDER},
        panel_ipc::Action,
    };

    #[test]
    fn preference_actions_are_owned_by_tray_and_validate_models() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.available_models = vec![LADDER[2].model.into()];
        app.change_preference(Action::SetModel(Some("unknown".into())));
        assert!(!mesh_tray::app_config::path(root.path()).exists());
        app.change_preference(Action::SetModel(Some(LADDER[2].model.into())));
        assert_eq!(
            AppConfig::load(root.path()).model.as_deref(),
            Some(LADDER[2].model)
        );
        app.change_preference(Action::SetModel(None));
        assert_eq!(AppConfig::load(root.path()).model, None);
        app.change_preference(Action::SetPrice {
            model: LADDER[2].model.into(),
            price: FREE,
        });
        assert_eq!(
            AppConfig::load(root.path()).price_for(LADDER[2].model),
            None
        );
    }

    #[test]
    fn another_model_does_not_wait_for_the_next_try_of_the_one_that_failed() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.available_models = vec![LADDER[2].model.into()];
        // Nothing really starts: an interrupted reset stands in the way.
        let profile = tempfile::tempdir().unwrap();
        mesh_tray::private_reset::retire(profile.path(), root.path()).unwrap();
        app.restarts = 3;
        app.restart_at = Some(Instant::now() + restart_delay(3));
        app.change_preference(Action::SetModel(Some(LADDER[2].model.into())));
        assert_eq!((app.restarts, app.restart_at), (0, None));
    }

    /// What the panel is told: the engine's error, then the last action's.
    fn shown(app: &mut App) -> (Option<String>, Option<String>) {
        app.publish_state();
        let state = app.published.as_ref().unwrap();
        (state.error.clone(), state.action_error.clone())
    }

    #[test]
    fn a_refused_action_says_so_until_the_next_one_and_is_no_engine_error() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.change_preference(Action::SetModel(Some("?".into())));
        assert!(app.error.is_none());
        let (engine, action) = shown(&mut app);
        assert_eq!(engine, None);
        assert!(action.unwrap().contains("not available"));
        app.dispatch("nothing");
        assert_eq!(shown(&mut app), (None, None));
    }

    #[test]
    fn a_refused_port_is_told_beside_the_reason_nothing_runs() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        let down = "Port 3232 is already in use.";
        app.error = Some(down.into());
        // Taken as well, by a listener of our own.
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = taken.local_addr().unwrap().port();
        let console = app.settings.console_port;
        app.change_preference(Action::SetPorts { api, console });
        let (engine, action) = shown(&mut app);
        assert_eq!(engine.as_deref(), Some(down));
        assert!(action.unwrap().contains(&api.to_string()));
        assert!(app.pending_settings.is_none());
    }

    #[test]
    fn busy_actions_do_not_change_saved_preferences() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.started = Some(Instant::now());
        app.change_preference(Action::SetModel(None));
        assert!(!mesh_tray::app_config::path(root.path()).exists());
    }
}
