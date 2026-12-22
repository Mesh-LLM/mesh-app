//! Read-only, bounded loopback requests. No peer-provided management URLs.
use std::time::Duration;

#[derive(Clone, Default)]
pub struct Snapshot {
    pub running: bool,
    pub pid: Option<u32>,
    pub private_owner: Option<String>,
    /// Models this node itself serves; Earning prices are keyed on these.
    pub serving_models: Vec<String>,
    /// Engine node state: "loading", "serving", "standby", "client".
    pub node_state: String,
    /// Model the engine is loading or serving, when it has one.
    pub model_name: String,
    /// Live inference counters, when the engine reports them.
    pub activity: Option<Activity>,
}

/// What the node is doing right now, from `/api/status` `routing_metrics`
/// (the same session counters the Buzz compute popover shows). Counters are
/// for this engine run, not lifetime totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Activity {
    /// Requests this node is handling right now.
    pub active: u64,
    /// Average generation speed, in tenths of a token per second.
    pub tps_tenths: Option<u64>,
    pub output_tokens: u64,
    pub completed: u64,
    /// Other nodes seen, and how many of them are serving a model.
    pub peers: u64,
    pub serving_peers: u64,
}

/// Project the engine status into `Activity`; `None` without routing metrics.
pub fn activity(value: &serde_json::Value) -> Option<Activity> {
    let m = value.get("routing_metrics")?.as_object()?;
    let count = |k: &str| m.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    let me = value["node_id"].as_str();
    let peers = |serving: bool| {
        value["peers"]
            .as_array()
            .map(|ps| {
                ps.iter()
                    .filter(|p| !serving || p["state"].as_str() == Some("serving"))
                    .filter_map(|p| p["id"].as_str())
                    .filter(|id| !id.is_empty() && Some(*id) != me)
                    .collect::<std::collections::HashSet<_>>()
                    .len() as u64
            })
            .unwrap_or(0)
    };
    Some(Activity {
        active: m
            .get("local_node")
            .and_then(|l| l["current_inflight_requests"].as_u64())
            .unwrap_or(0),
        tps_tenths: m
            .get("avg_tokens_per_second")
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| (v * 10.0).round() as u64),
        output_tokens: count("completion_tokens_observed"),
        completed: count("successful_requests"),
        peers: peers(false),
        serving_peers: peers(true),
    })
}

/// The status line while the engine comes up with nothing more to say.
pub const STARTING: &str = "Mesh is starting…";

/// What people call the model this node serves, when this app did not pick it:
/// the engine's own config declares it, or the engine chose it.
pub fn served_name(s: &Snapshot) -> Option<String> {
    let id = s.serving_models.first().filter(|_| s.running)?;
    let name = short_model(&s.model_name);
    Some(if name.is_empty() {
        short_model(id)
    } else {
        name
    })
}

/// Short, human status for the menu, from the engine's own state.
pub fn describe(s: &Snapshot) -> String {
    let model = short_model(&s.model_name);
    match (s.node_state.as_str(), model.is_empty()) {
        ("loading", false) => format!("Loading {model}…"),
        ("loading", true) => "Loading a model…".into(),
        ("serving", false) => format!("Sharing {model}"),
        ("serving", true) => "Sharing".into(),
        ("client", _) => "Connected, not sharing".into(),
        _ => "Connected, no model loaded".into(),
    }
}

/// "unsloth/Qwen3.8-27B-GGUF:UD-Q4_K_M" -> "Qwen3.8-27B".
fn short_model(name: &str) -> String {
    let name = name.trim();
    let name = name.rsplit('/').next().unwrap_or(name);
    let name = name.split([':', '@']).next().unwrap_or(name);
    name.trim_end_matches("-GGUF")
        .trim_end_matches(".gguf")
        .to_string()
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(2))
        .redirects(0)
        .build()
}

fn get(port: u16, path: &str) -> Result<serde_json::Value, String> {
    let response = agent()
        .get(&format!("http://127.0.0.1:{port}{path}"))
        .call()
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    use std::io::Read;
    response
        .into_reader()
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Mesh response too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

/// The start of the node id the engine on `port` runs as.
pub fn node_id(port: u16) -> Option<String> {
    Some(get(port, "/api/status").ok()?["node_id"].as_str()?.into())
}

pub fn snapshot(port: u16) -> Snapshot {
    let Ok(value) = get(port, "/api/status") else {
        return Snapshot::default();
    };
    if !value["peers"].is_array() {
        return Snapshot::default();
    }

    let pid = value["local_instances"]
        .as_array()
        .and_then(|instances| {
            instances
                .iter()
                .find(|instance| instance["is_self"].as_bool() == Some(true))
        })
        .and_then(|instance| instance["pid"].as_u64())
        .and_then(|pid| u32::try_from(pid).ok());
    Snapshot {
        pid,
        running: true,
        activity: activity(&value),
        node_state: value["node_state"].as_str().unwrap_or_default().to_string(),
        model_name: value["model_name"].as_str().unwrap_or_default().to_string(),
        serving_models: value["serving_models"]
            .as_array()
            .map(|models| {
                models
                    .iter()
                    .filter_map(|m| m.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        private_owner: value["owner"]["owner_id"]
            .as_str()
            .filter(|_| {
                value["owner"]["verified"].as_bool() == Some(true)
                    && value["publication_state"].as_str() == Some("private")
                    && matches!(
                        value["runtime"]["daemon_state"].as_str(),
                        Some("ready_idle" | "ready_proxying" | "ready_serving")
                    )
            })
            .map(String::from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_model_the_app_did_not_pick_is_named_once_it_is_served() {
        let mut s = Snapshot {
            running: true,
            model_name: "unsloth/Qwen3.8-27B-GGUF:UD-Q4_K_M".into(),
            ..Default::default()
        };
        assert_eq!(served_name(&s), None, "loading is not serving");
        s.serving_models = vec!["3f9a0c".into()];
        assert_eq!(served_name(&s).as_deref(), Some("Qwen3.8-27B"));
        s.model_name.clear();
        assert_eq!(served_name(&s).as_deref(), Some("3f9a0c"));
        s.running = false;
        assert_eq!(served_name(&s), None);
    }

    #[test]
    fn unavailable_daemon_is_not_ready() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(!snapshot(port).running);
    }
}

/// A fresh read from the retained child, not the pre-restart status snapshot.
pub fn private_invite(port: u16, pid: u32, owner: &str) -> Result<String, String> {
    let value = get(port, "/api/status")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    checked_private_invite(&value, pid, owner, now)
}
fn checked_private_invite(
    value: &serde_json::Value,
    pid: u32,
    owner: &str,
    now: u128,
) -> Result<String, String> {
    let owned = value["local_instances"]
        .as_array()
        .is_some_and(|instances| {
            instances.iter().any(|i| {
                i["is_self"].as_bool() == Some(true) && i["pid"].as_u64() == Some(u64::from(pid))
            })
        });
    if !owned
        || value["publication_state"].as_str() != Some("private")
        || value["nostr_discovery"].as_bool() != Some(false)
        || value["owner"]["owner_id"].as_str() != Some(owner)
        || value["owner"]["verified"].as_bool() != Some(true)
        || value["owner"]["status"].as_str() != Some("verified")
        || value["owner"]["cert_id"]
            .as_str()
            .is_none_or(|id| id.is_empty())
        || !matches!(
            value["runtime"]["daemon_state"].as_str(),
            Some("ready_idle" | "ready_proxying" | "ready_serving")
        )
        || value["owner"]["expires_at_unix_ms"]
            .as_u64()
            .is_none_or(|expiry| u128::from(expiry) <= now)
    {
        return Err("Private Mesh is not ready with this profile's verified identity. Retry startup, then share the reply.".into());
    }
    let token = value["token"]
        .as_str()
        .ok_or("Mesh has not supplied an invite yet.")?;
    // A requirement-aware Mesh returns an empty token rather than a bad one
    // when it can neither mint nor re-share: the engine logs "refusing to emit
    // legacy invite token" and hands back "" (`node_identity.rs:181-185`). That
    // is the one case the user can act on, so it says what to do.
    if token.is_empty() {
        return Err(
            "This invite has expired. Ask the person who invited you for a new one — only the node that started this Mesh can make one."
                .into(),
        );
    }
    crate::settings::validate_invite(token)?;
    Ok(token.into())
}
#[cfg(test)]
mod private_tests {
    use super::*;
    #[test]
    fn reply_requires_fresh_owned_private_identity() {
        let v = serde_json::json!({"local_instances":[{"is_self":true,"pid":42}],"publication_state":"private","nostr_discovery":false,"owner":{"owner_id":"owner","verified":true,"status":"verified","expires_at_unix_ms":999,"cert_id":"certificate"},"token":"complete-token","runtime":{"daemon_state":"ready_idle"}});
        assert_eq!(
            checked_private_invite(&v, 42, "owner", 100).unwrap(),
            "complete-token"
        );
        assert!(checked_private_invite(&v, 43, "owner", 100).is_err());
        assert!(checked_private_invite(&v, 42, "other", 100).is_err());
        assert!(checked_private_invite(&v, 42, "owner", 999).is_err());
        for (field, bad) in [
            ("publication_state", serde_json::json!("public")),
            ("nostr_discovery", serde_json::json!(true)),
            ("token", serde_json::json!("bad token")),
        ] {
            let mut v = v.clone();
            v[field] = bad;
            assert!(checked_private_invite(&v, 42, "owner", 100).is_err());
        }
        // An expired requirement-aware Mesh returns "", and the user is told
        // what to do about it rather than shown a validation complaint.
        let mut expired = v.clone();
        expired["token"] = "".into();
        let message = checked_private_invite(&expired, 42, "owner", 100).unwrap_err();
        assert!(message.contains("expired"), "{message}");
        assert!(message.contains("new one"), "{message}");
        let mut not_ready = v.clone();
        not_ready["runtime"]["daemon_state"] = "starting".into();
        assert!(checked_private_invite(&not_ready, 42, "owner", 100).is_err());
        not_ready = v.clone();
        not_ready["owner"]["cert_id"] = "".into();
        assert!(checked_private_invite(&not_ready, 42, "owner", 100).is_err());
        let mut v = v;
        v["owner"]["verified"] = false.into();
        assert!(checked_private_invite(&v, 42, "owner", 100).is_err());
    }
}

#[cfg(test)]
mod describe_tests {
    use super::*;

    #[test]
    fn activity_reads_session_counters_and_other_peers() {
        let v = serde_json::json!({"node_id":"me","routing_metrics":{
            "completion_tokens_observed":1912,"successful_requests":7,
            "local_node":{"current_inflight_requests":2},"avg_tokens_per_second":12.46},
            "peers":[{"id":"me","state":"serving"},{"id":"a","state":"serving"},
                     {"id":"a","state":"serving"},{"id":"b","state":"client"}]});
        assert_eq!(
            activity(&v),
            Some(Activity {
                active: 2,
                tps_tenths: Some(125),
                output_tokens: 1912,
                completed: 7,
                peers: 2,
                serving_peers: 1,
            })
        );
        assert_eq!(activity(&serde_json::json!({"peers":[]})), None);
        let idle = activity(&serde_json::json!({"routing_metrics":{"avg_tokens_per_second":0.0}}));
        assert_eq!(idle.unwrap().tps_tenths, None);
    }

    fn snap(state: &str, model: &str) -> Snapshot {
        Snapshot {
            node_state: state.into(),
            model_name: model.into(),
            ..Default::default()
        }
    }

    #[test]
    fn says_what_the_engine_is_doing() {
        let m = "unsloth/Qwen3.8-27B-GGUF:UD-Q4_K_M";
        assert_eq!(describe(&snap("loading", m)), "Loading Qwen3.8-27B…");
        assert_eq!(describe(&snap("serving", m)), "Sharing Qwen3.8-27B");
        assert_eq!(describe(&snap("client", "")), "Connected, not sharing");
        assert_eq!(describe(&snap("standby", "")), "Connected, no model loaded");
    }
}
