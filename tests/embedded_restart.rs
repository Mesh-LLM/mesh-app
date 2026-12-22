//! Real tray lifecycle and reset against an isolated engine with no plugins.
//! The engine runs as a child of this binary (`--engine`), exactly as in the app.
//! The node is payment-agnostic: without `pay-lightning` installed, payment
//! commands must report Unavailable and leave any existing wallet untouched.
use mesh_tray::lifecycle;

use mesh_tray::payments::{Client, Command, Error};
use mesh_tray::settings::{Connection, Settings};
use std::time::{Duration, Instant};

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == [lifecycle::ENGINE_ARG] {
        let result = lifecycle::run_engine_process();
        if let Err(e) = &result {
            eprintln!("engine: {e}");
        }
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    if let [a, b, c, name] = args.as_slice() {
        if (a.as_str(), b.as_str(), c.as_str()) == ("--log-format", "json", "--plugin") {
            let result = tokio::runtime::Runtime::new().unwrap().block_on(
                mesh_llm_sdk::plugin::run_plugin_process(name.clone(), Vec::new()),
            );
            std::process::exit(if result.is_ok() { 0 } else { 1 });
        }
    }
    // Windows takes the home folder from the account, not from a variable, so
    // the engine would write its node identity into the user's own profile.
    if cfg!(windows)
        && std::env::var_os("CI").is_none()
        && std::env::var_os("MESH_TRAY_RESTART_REAL_PROFILE").is_none()
    {
        println!(
            "embedded_restart: skipped, it would touch this account's ~/.mesh-llm \
             (set MESH_TRAY_RESTART_REAL_PROFILE=1 to run it anyway)"
        );
        return;
    }
    // Before starting any threads. No owner keystore exists in this fresh HOME,
    // so runtime owner resolution never enters the native Keychain load path.
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("HOME", home.path());
    #[cfg(windows)]
    {
        std::env::set_var("USERPROFILE", home.path());
        std::env::set_var("MESH_LLM_NODE_KEY_PATH", home.path().join("node.key"));
    }
    std::env::set_var("MESH_LLM_PLUGIN_DIR", home.path().join("plugins"));
    std::env::set_var("MESH_LLM_RUNTIME_ROOT", home.path().join("runtime"));
    // Reset looks there too, and would find a developer's own engine.
    std::env::remove_var("XDG_RUNTIME_DIR");
    std::env::remove_var("MESH_LLM_OWNER_PASSPHRASE");
    std::env::remove_var("MESH_LLM_EPHEMERAL_KEY");
    let profile = home.path().join(".mesh-llm");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(home.path().join(".mesh-app")).unwrap();
    lifecycle::Engine::verify_restart_safe().unwrap();
    std::fs::write(profile.join("config.toml"), "version = 1\n").unwrap();
    let model = std::env::var("MESH_TRAY_RESTART_MODEL").ok();
    let settings = Settings {
        share_compute: model.is_some(),
        connection: Connection::Automatic,
        api_port: port(),
        console_port: port(),
        ..Settings::default()
    };
    // Synthetic preservation fixture, not a provisioned wallet or spendable funds.
    let wallet = profile.join("payments/wallet-provider.json");
    std::fs::create_dir_all(wallet.parent().unwrap()).unwrap();
    let wallet_pin = br#"{"plugin":"wallet-lexe","wallet_id":"preserve-test-wallet","provider":"lexe","network":"mainnet"}"#;
    std::fs::write(&wallet, wallet_pin).unwrap();
    let seed = profile.join("payments/lexe/seedphrase.txt");
    std::fs::create_dir_all(seed.parent().unwrap()).unwrap();
    let seed_fixture = b"synthetic preservation fixture - not a valid wallet seed";
    std::fs::write(&seed, seed_fixture).unwrap();
    for cycle in 0..3 {
        let mut engine = lifecycle::Engine::start(lifecycle::EngineSpec {
            settings: settings.clone(),
            profile: profile.clone(),
            model: model.clone(),
            share_compute: settings.share_compute,
            isolated_network: true,
            download_progress: None,
        })
        .expect("start tray engine");
        assert_ne!(
            engine.id(),
            std::process::id(),
            "engine must be a child process"
        );
        let client = Client::new(settings.console_port);
        let status = format!("http://127.0.0.1:{}/api/status", settings.console_port);
        let deadline = Instant::now() + Duration::from_secs(60);
        while ureq::get(&status).call().is_err() {
            assert!(
                Instant::now() < deadline,
                "console unavailable in cycle {cycle}"
            );
            assert!(engine.try_wait().unwrap().is_none(), "engine exited");
            std::thread::sleep(Duration::from_millis(100));
        }
        for command in [Command::Policy { value: None }, Command::Balance] {
            assert_eq!(
                client.execute::<serde_json::Value>(&command),
                Err(Error::Unavailable),
                "no payments plugin is installed"
            );
        }
        mesh_tray::payment_reset::disable(&client).expect("nothing to turn off without it");
        assert_eq!(std::fs::read(&wallet).unwrap(), wallet_pin);
        assert_eq!(std::fs::read(&seed).unwrap(), seed_fixture);
        // An engine that only uses the mesh registers no runtime.
        if settings.share_compute {
            assert!(
                mesh_tray::private_reset::ensure_no_runtime().is_err(),
                "a sharing engine must block a reset"
            );
        }
        if model.is_some() {
            println!(
                "embedded_restart: serving cycle {cycle} api={} console={}",
                settings.api_port, settings.console_port
            );
            std::thread::sleep(Duration::from_secs(20));
        }
        lifecycle::request_stop(&mut engine).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(result) = engine.try_wait().unwrap() {
                assert_eq!(result, "stopped");
                break;
            }
            assert!(Instant::now() < deadline, "shutdown timed out");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            std::fs::read_dir(&profile).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".mesh-config-snapshot-")
            }),
            "normal shutdown left a config snapshot"
        );
        mesh_tray::private_reset::ensure_no_runtime().expect("a stopped engine allows a reset");
        mesh_tray::private_reset::retire(&profile, &home.path().join(".mesh-app")).unwrap();
        mesh_tray::private_reset::finish(&home.path().join(".mesh-app")).unwrap();
        assert_eq!(std::fs::read(&wallet).unwrap(), wallet_pin);
        assert_eq!(std::fs::read(&seed).unwrap(), seed_fixture);
        println!("embedded_restart: reset/stop cycle {cycle} passed");
    }
}
