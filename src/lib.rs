//! Launcher-owned pieces, separate from platform presentation.

/// How the app names the machine it runs on.
pub const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else if cfg!(windows) {
    "this PC"
} else {
    "this computer"
};

pub mod advanced;
pub mod agent_launch;
pub mod agent_setup;
pub mod app_config;
pub mod awake;
pub mod data_limit;
pub mod engine_runtime;
pub mod fx;
pub mod gaming;
mod graphics;
mod https;
pub mod identity;
pub mod login;
pub mod model_fetch;
mod model_hardware;
pub mod model_selection;
pub mod other_engine;
pub mod panel_ipc;
pub mod presence;
pub mod pressure;
pub mod qr;
pub mod settings;
pub mod share_rules;
pub mod status;
pub mod text_size;

pub mod reset;

pub mod runtime_config;
pub mod startup_log;
pub mod updates;

pub mod payments;

pub mod private_reset;

pub mod lifecycle;
pub mod payment_reset;
#[cfg(windows)]
pub mod session_end;
pub mod wallet_setup;
#[cfg(windows)]
mod windows_console;
