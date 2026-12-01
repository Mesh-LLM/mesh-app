//! Real engine, real Lexe wallet, throwaway profile. Opt-in; touches no funds.
//!
//!   MESH_TRAY_WALLET_E2E=1 MESH_TRAY_WALLET_ARCHIVE=… MESH_TRAY_PAYMENTS_ARCHIVE=… \
//!     cargo test --test isolated_wallet
//!
//! Starts the embedded engine client-only (no model) in a temp config dir, so
//! its payments ledger and wallet live in that dir and are deleted afterwards.
//! No mesh join, no publishing. Drives every command the tray's
//! wallet client sends. `Fund` only creates an invoice; nothing is paid.
//! Each run provisions a fresh, empty mainnet Lexe wallet over the network.
use mesh_llm_sdk::MeshNode;
use mesh_tray::payments::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn main() {
    // Only built-in blobstore re-execs this binary; wallets are installed plugins.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [a, b, c, name] = args.as_slice() {
        if (a.as_str(), b.as_str(), c.as_str()) == ("--log-format", "json", "--plugin") {
            let result = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(mesh_llm_sdk::plugin::run_plugin_process(
                    name.clone(),
                    Vec::new(),
                ));
            std::process::exit(if result.is_ok() { 0 } else { 1 });
        }
    }
    if std::env::var_os("MESH_TRAY_WALLET_E2E").is_none() {
        println!("isolated_wallet: skipped (set MESH_TRAY_WALLET_E2E=1)");
        return;
    }
    let archive = std::env::var_os("MESH_TRAY_WALLET_ARCHIVE")
        .map(std::path::PathBuf::from)
        .expect("set MESH_TRAY_WALLET_ARCHIVE to the verified native lexe-wallet v0.1.0 archive");
    let archive = archive.canonicalize().expect("wallet archive must exist");
    let payments = std::env::var_os("MESH_TRAY_PAYMENTS_ARCHIVE")
        .map(std::path::PathBuf::from)
        .expect("set MESH_TRAY_PAYMENTS_ARCHIVE to the verified pay-lightning v0.1.2 archive");
    let payments = payments
        .canonicalize()
        .expect("payments archive must exist");
    // The engine also writes node state (last-mesh, ownership, logs, plugin
    // sockets) under $HOME/.mesh-llm regardless of config_path. Point HOME at
    // a temp dir before any thread starts; the wallet plugin inherits it.
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("HOME", home.path());
    // Never reuse the operator's plugin store in a throwaway wallet test.
    std::env::set_var("MESH_LLM_PLUGIN_DIR", home.path().join("plugins"));
    let options = mesh_llm_sdk::plugin_install::install::PluginInstallOptions::from_env().unwrap();
    mesh_llm_sdk::plugin_install::install::install_plugin_archive(
        "lexe-wallet",
        "0.1.0",
        &archive,
        &options,
        &mut |_| {},
    )
    .expect("install wallet into isolated plugin store");
    mesh_llm_sdk::plugin_install::install::install_plugin_archive(
        "pay-lightning",
        "0.1.2",
        &payments,
        &options,
        &mut |_| {},
    )
    .expect("install payments into isolated plugin store");
    round_trip();
    drop(home);
    println!("isolated_wallet: ok");
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn step<T>(label: &str, t: Instant, r: Result<T, Error>) -> T {
    match r {
        Ok(v) => {
            eprintln!("  {label}: ok ({:?})", t.elapsed());
            v
        }
        Err(e) => panic!("{label}: {e:?} after {:?}", t.elapsed()),
    }
}

fn round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (api, console) = (free_port(), free_port());
    let node = MeshNode::builder()
        .client()
        .api_port(api)
        .console_port(console)
        .console_ui(true)
        .config_path(dir.path().join("config.toml"))
        .isolated_config(false)
        .auto_join(false)
        .publish(false)
        .startup_timeout(Duration::from_secs(120));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let t = Instant::now();
    let handle = rt.block_on(node.start()).expect("engine start");
    eprintln!("  engine started ({:?})", t.elapsed());

    let c = Client::new(console);
    let before: PolicyStatus = step(
        "read policy",
        t,
        c.execute(&Command::Policy { value: None }),
    );
    eprintln!("    default mode {:?}", before.mode);
    let _: serde_json::Value = step(
        "save policy",
        t,
        c.execute(&Command::Policy {
            value: Some(Policy {
                mode: Mode::FreeOnly,
                daily_budget_msat: Some(1_234_000),
            }),
        }),
    );
    let saved: PolicyStatus = step(
        "re-read policy",
        t,
        c.execute(&Command::Policy { value: None }),
    );
    assert_eq!(saved.mode, Mode::FreeOnly);
    assert_eq!(saved.daily_budget_msat, Some(1_234_000));

    let price = Pricing {
        input_msat_per_million: 100_000,
        output_msat_per_million: 300_000,
        cache_discount_percent: 50,
    };
    let _: serde_json::Value = step(
        "save price",
        t,
        c.execute(&Command::SetPricing {
            model: "isolated-check".into(),
            value: Some(price.clone()),
        }),
    );
    let prices: BTreeMap<String, Pricing> = step("read pricing", t, c.execute(&Command::Pricing));
    assert_eq!(prices.get("isolated-check"), Some(&price));

    let balance: Balance = step("balance", t, c.execute(&Command::Balance));
    assert_eq!(balance.spendable_msat, 0, "fresh wallet must be empty");

    let invoice: FundingInvoice = step(
        "fund invoice",
        t,
        c.execute(&Command::Fund {
            amount_msat: Some(10_000),
        }),
    );
    assert!(invoice.bolt11.starts_with("lnbc"), "mainnet bolt11");
    assert_eq!(invoice.amount_msat, Some(10_000));
    assert!(!invoice.payment_hash.is_empty());

    let txs: Vec<Transaction> = step(
        "transactions",
        t,
        c.execute(&Command::Transactions { limit: 50 }),
    );
    assert!(txs.iter().all(|tx| tx.status != PaymentStatus::Succeeded));

    // What switching to Private does: spending off, every price removed.
    mesh_tray::payment_reset::disable(&c).expect("private off");
    eprintln!("  private off: ok ({:?})", t.elapsed());
    let prices: BTreeMap<String, Pricing> = step(
        "read pricing after private",
        t,
        c.execute(&Command::Pricing),
    );
    assert!(prices.is_empty(), "private must leave no prices");

    rt.block_on(handle.stop()).expect("engine stop");
    eprintln!("  engine stopped ({:?})", t.elapsed());
}
