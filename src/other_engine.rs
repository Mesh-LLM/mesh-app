//! Another engine on this computer sharing as the same node.
//!
//! An engine that shares loads the profile's node key, whoever started it. Two
//! at once are one node to everyone else, which reaches only one of them, so
//! this app's own then only uses the mesh. A client has a key of its own and is
//! no trouble, and neither is an engine given another key.
use std::path::{Path, PathBuf};

/// Only a clear answer counts: an engine that cannot be read or asked blocks
/// nothing, and does not hide the others. `ours` is the console port of this
/// app's own engine, while it runs.
pub fn shares_our_node(ours: Option<u16>) -> bool {
    let (Ok(roots), Ok(key)) = (
        crate::private_reset::runtime_roots(),
        mesh_llm_sdk::identity::default_node_key_path(),
    ) else {
        return false;
    };
    shares_node(&roots, &key, ours)
}

fn shares_node(roots: &[PathBuf], key: &Path, this_app: Option<u16>) -> bool {
    let Ok(key) = mesh_llm_sdk::identity::load_node_key_bytes_from_path(key) else {
        return false;
    };
    let ours = node_id(&key);
    roots
        .iter()
        .flat_map(|root| crate::private_reset::live_engines(root).unwrap_or_default())
        .filter_map(|engine| crate::private_reset::console_port(&engine.ok()?))
        .filter(|port| Some(*port) != this_app)
        .filter_map(crate::status::node_id)
        // The engine gives the start of its id, not all of it.
        .any(|theirs| theirs.len() >= 10 && ours.starts_with(&theirs))
}

/// The id others know a node by: its public key, in hex.
fn node_id(key: &[u8; 32]) -> String {
    ed25519_dalek::SigningKey::from_bytes(key)
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers `/api/status` as an engine with this id would, and goes on when
    /// its lock is let go. Returns the lock and the port.
    fn engine(root: &Path, node_id: &str) -> (std::fs::File, u16) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = format!(r#"{{"node_id":"{node_id}"}}"#);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 1024]);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let slot = root.join("123");
        std::fs::create_dir_all(&slot).unwrap();
        std::fs::write(slot.join("owner.json"), format!(r#"{{"api_port":{port}}}"#)).unwrap();
        let lock = std::fs::File::create(slot.join("lock")).unwrap();
        fs2::FileExt::lock_exclusive(&lock).unwrap();
        (lock, port)
    }

    #[test]
    fn only_a_live_engine_with_our_key_is_in_the_way() {
        let root = tempfile::tempdir().unwrap();
        let roots = [root.path().to_owned()];
        let key = root.path().join("key");
        let shares = |this_app| shares_node(&roots, &key, this_app);
        assert!(!shares(None), "no key yet, no node");
        mesh_llm_sdk::identity::save_node_key_bytes_to_path(&key, &[7; 32]).unwrap();
        assert!(!shares(None), "nothing runs");

        // An entry that cannot be read, here a folder in the lock's place, does
        // not hide the engine beside it.
        std::fs::create_dir_all(root.path().join("0/lock")).unwrap();
        let engines = crate::private_reset::live_engines(root.path()).unwrap();
        assert!(matches!(engines[..], [Err(_)]));
        let ours = node_id(&[7; 32]);
        let (running, port) = engine(root.path(), &ours[..10]);
        assert!(shares(None));
        assert!(!shares(Some(port)), "this app's own");
        // Closing it is not enough on Unix: a program that another test starts
        // right then holds the lock too, until it is running.
        fs2::FileExt::unlock(&running).unwrap();
        drop(running);
        assert!(!shares(None), "it has ended");

        let _other = engine(root.path(), &node_id(&[8; 32])[..10]);
        assert!(!shares(None), "a client, or another key");
    }
}
