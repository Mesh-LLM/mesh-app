//! Local operator contract. Constructing this client performs no wallet calls.
//! Wallet reads/funding must follow an explicit user setup/action, never polling
//! on first mount. The engine ledger, not launcher preferences, owns policy.
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::time::Duration;

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

// Payments live in the `pay-lightning` plugin; the node reaches it through
// `POST /api/plugins/pay-lightning/tools/control`. These types mirror its
// `ControlCommand` contract (Mesh-LLM/ln-payments-plugin
// `mesh-llm-payments-types`), declared here so the tray does not link the
// plugin's Lightning stack.
pub const PLUGIN: &str = "pay-lightning";
const OPERATION: &str = "control";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    FreeOnly,
    Automatic,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Policy {
    pub mode: Mode,
    pub daily_budget_msat: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pricing {
    pub input_msat_per_million: u64,
    pub output_msat_per_million: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_discount_percent: u8,
}

fn is_zero(value: &u8) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FundingInvoice {
    pub bolt11: String,
    pub payment_hash: String,
    pub payee: String,
    pub amount_msat: Option<u64>,
    pub expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaymentStatus {
    Pending,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Transaction {
    pub id: String,
    pub payment_hash: Option<String>,
    pub inbound: bool,
    pub amount_msat: u64,
    pub fee_msat: u64,
    pub status: PaymentStatus,
    #[serde(default)]
    pub claiming: bool,
    #[serde(default)]
    pub status_msg: Option<String>,
    pub created_at_ms: u64,
    pub settled_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Balance,
    InspectInvoice {
        invoice: String,
    },
    Transactions {
        limit: usize,
    },
    Fund {
        #[serde(default)]
        amount_msat: Option<u64>,
    },
    Send {
        invoice: String,
        amount_msat: Option<u64>,
        max_fee_msat: u64,
    },
    Pending,
    Blocked,
    Unblock {
        peer: String,
    },
    Policy {
        value: Option<Policy>,
    },
    Pricing,
    SetPricing {
        model: String,
        value: Option<Pricing>,
    },
}

#[derive(Debug, Deserialize)]
pub struct PolicyStatus {
    pub mode: Mode,
    pub daily_budget_msat: Option<u64>,
    pub spent_today_msat: u64,
    pub remaining_daily_budget_msat: u64,
}

#[derive(Debug, Deserialize)]
pub struct Balance {
    pub spendable_msat: u64,
    pub available_for_inference_msat: u64,
}

/// What the wallet reports for one funding invoice. Absence from a bounded
/// list is `Unknown`, never "not paid". An invoice nobody has paid yet is
/// `Unknown` too: the wallet lists it as pending from the start, and only
/// `claiming` says that a payment is arriving.
#[derive(Debug, PartialEq, Eq)]
pub enum Receipt {
    Received(u64),
    Pending,
    Failed,
    Unknown,
}

pub fn receipt(transactions: &[Transaction], payment_hash: &str) -> Receipt {
    match transactions
        .iter()
        .find(|t| t.inbound && t.payment_hash.as_deref() == Some(payment_hash))
    {
        Some(t) => match t.status {
            PaymentStatus::Succeeded => Receipt::Received(t.amount_msat),
            PaymentStatus::Pending if t.claiming => Receipt::Pending,
            PaymentStatus::Pending => Receipt::Unknown,
            PaymentStatus::Failed => Receipt::Failed,
        },
        None => Receipt::Unknown,
    }
}

/// Side-effect free: Mesh keeps wallet state under `<profile>/payments`. A pin
/// or a legacy Lexe directory means a wallet already exists, so the menu shows
/// its balance instead of offering to create one. Never provisions anything.
pub fn wallet_exists(profile: &std::path::Path) -> bool {
    let payments = profile.join("payments");
    payments.join("wallet-provider.json").exists() || payments.join("lexe").is_dir()
}

/// `1234567` msat -> `"1,234 sats"`. Sub-sat remainders are truncated for
/// display only; every amount sent to Mesh stays exact msat.
pub fn format_sats(msat: u64) -> String {
    let digits = (msat / 1000).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} {}", if msat / 1000 == 1 { "sat" } else { "sats" })
}

fn validate(command: &Command) -> Result<(), Error> {
    match command {
        Command::Policy {
            value: Some(policy),
        } if policy.mode == Mode::Automatic
            && !policy.daily_budget_msat.is_some_and(valid_amount) =>
        {
            Err(Error::InvalidInput("Enter a positive daily allowance"))
        }
        Command::SetPricing { model, value } => {
            if model.trim().is_empty() {
                return Err(Error::InvalidInput("Select a served model"));
            }
            if value.as_ref().is_some_and(|price| {
                !valid_amount(price.input_msat_per_million)
                    || !valid_amount(price.output_msat_per_million)
            }) {
                return Err(Error::InvalidInput("Paid prices must be positive"));
            }
            Ok(())
        }
        Command::Fund {
            amount_msat: Some(amount_msat),
        } if !valid_amount(*amount_msat) => {
            Err(Error::InvalidInput("Enter a positive funding amount"))
        }
        _ => Ok(()),
    }
}

fn valid_amount(value: u64) -> bool {
    value > 0 && value <= i64::MAX as u64
}

/// Exact whole-satoshi input for the first native forms. No floating point.
pub fn sats_to_msat(input: &str) -> Result<u64, Error> {
    let input = input.trim();
    if input.is_empty() || !input.bytes().all(|c| c.is_ascii_digit()) {
        return Err(Error::InvalidInput("Enter a whole number of sats"));
    }
    input
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(1000))
        .filter(|n| valid_amount(*n))
        .ok_or(Error::InvalidInput("Amount is zero or too large"))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidInput(&'static str),
    /// `pay-lightning` (or its wallet) is not installed or not running.
    Unavailable,
    /// HTTP status and the engine's `error` text, when it gave one.
    Rejected(u16, Option<String>),
    Transport,
    InvalidResponse,
}

/// Only loopback, no redirects, bounded body, and no automatic write retries.
/// Call from a worker, never the native event loop. The node explains
/// refusals as `{"error": "..."}`, and a plugin's own refusal as
/// `{"error": {"message": "..."}}`; keep that text so the user sees why, not
/// just a status code.
fn engine_error(response: ureq::Response) -> Option<String> {
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_RESPONSE)
        .read_to_end(&mut bytes)
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let error = &value["error"];
    error
        .as_str()
        .or_else(|| error["message"].as_str())
        .map(|s| s.chars().take(300).collect())
}

/// The body of a 200, or why there is none.
fn read<T: serde::de::DeserializeOwned>(
    answer: Result<ureq::Response, ureq::Error>,
) -> Result<T, Error> {
    let response = answer.map_err(|error| match error {
        ureq::Error::Status(404 | 501, _) => Error::Unavailable,
        ureq::Error::Status(code, response) => Error::Rejected(code, engine_error(response)),
        ureq::Error::Transport(_) => Error::Transport,
    })?;
    if response.status() != 200 {
        return Err(Error::Rejected(response.status(), engine_error(response)));
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Transport)?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(Error::InvalidResponse);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
}

pub struct Client {
    port: u16,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(10))
                .redirects(0)
                // Reusing a pooled connection to the console failed the next
                // request with Transport (tests/isolated_wallet.rs). One per call.
                .max_idle_connections(0)
                .build(),
        }
    }

    /// Whether the engine has the payments plugin, running or not. The app only
    /// installs it once the user wants to pay or to be paid.
    pub fn has_plugin(&self) -> Result<bool, Error> {
        #[derive(Deserialize)]
        struct Plugin {
            name: String,
        }
        let url = format!("http://127.0.0.1:{}/api/plugins", self.port);
        let plugins: Vec<Plugin> = read(self.agent.get(&url).call())?;
        Ok(plugins.iter().any(|plugin| plugin.name == PLUGIN))
    }

    pub fn execute<T: serde::de::DeserializeOwned>(&self, command: &Command) -> Result<T, Error> {
        validate(command)?;
        let body =
            serde_json::to_string(command).map_err(|_| Error::InvalidInput("Invalid command"))?;
        read(
            self.agent
                .post(&format!(
                    "http://127.0.0.1:{}/api/plugins/{PLUGIN}/tools/{OPERATION}",
                    self.port
                ))
                .set("Content-Type", "application/json")
                .send_string(&body),
        )
    }
}

#[cfg(test)]
mod tests;
