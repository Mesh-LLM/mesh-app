//! Say why the runtime stopped, using its own last words.
//!
//! When startup fails there is no console to open, so the reason has to travel
//! with the error the user is already looking at. The runtime writes one line
//! that starts with [`LAST_WORDS`] before exiting; that line is the explanation,
//! like the `"level":"fatal"` one of a runtime in its own program. If there is
//! neither we fall back to the last thing written, which is better than sending
//! the user to a log they then have to read themselves.
use std::io::Read;
use std::path::Path;

/// Bytes of log read from the end. Enough for a fatal line and its neighbours,
/// small enough that a multi-megabyte log costs nothing to explain.
const TAIL: u64 = 64 * 1024;

/// Above this, mesh.log starts again. The one before is kept beside it.
const FULL: u64 = 10 * 1024 * 1024;

/// What starts the line that a Mesh process ends with when it fails.
pub const LAST_WORDS: &str = "Mesh: ";

/// The runtime's own reason for stopping, if it left one.
///
/// `from` is the log length recorded when this run was started, so a fatal line
/// left by an earlier run is never reported as this run's reason.
pub fn reason(log: &Path, from: u64) -> Option<String> {
    reason_in(&tail(log, from)?)
}

/// Start mesh.log again once it is full; whether it was. The tray and its engine
/// keep it open, so it is emptied in place: each of their lines goes to the end
/// of the file, wherever that is.
pub fn trim(root: &Path) -> bool {
    trim_above(root, FULL)
}

fn trim_above(root: &Path, full: u64) -> bool {
    let log = root.join("mesh.log");
    if !log.metadata().is_ok_and(|meta| meta.len() > full) {
        return false;
    }
    // A full disk is one more reason to empty it.
    if let Err(e) = std::fs::copy(&log, root.join("mesh.log.old")) {
        eprintln!("Could not keep the full log: {e}");
    }
    let emptied = std::fs::OpenOptions::new()
        .write(true)
        .open(&log)
        .and_then(|file| file.set_len(0));
    emptied.is_ok()
}

fn tail(log: &Path, from: u64) -> Option<String> {
    use std::io::Seek;
    let mut file = std::fs::File::open(log).ok()?;
    let len = file.metadata().ok()?.len();
    let start = from.min(len).max(len.saturating_sub(TAIL));
    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start)).ok()?;
    }
    let mut text = String::new();
    // Lossy: a partial line at the seek point, or non-UTF8 native output, must
    // not lose the fatal line that follows it.
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    text.push_str(&String::from_utf8_lossy(&bytes));
    Some(text)
}

fn reason_in(text: &str) -> Option<String> {
    let mut last_line = None;
    let mut last_words = None;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        last_line = Some(line);
        last_words = line.strip_prefix(LAST_WORDS).or(last_words);
        if let Some(message) = fatal_message(line) {
            return Some(message);
        }
    }
    last_words.or(last_line).map(|line| line.trim().to_string())
}

/// Pull the human message out of a fatal JSON log line. Returns `None` for any
/// other line, including errors and warnings the runtime recovered from.
fn fatal_message(line: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let object = value.as_object()?;
    let field = |name: &str| object.get(name).and_then(|v| v.as_str()) == Some("fatal");
    if !(field("level") || field("event")) {
        return None;
    }
    let message = object
        .get("fatal")
        .or_else(|| object.get("message"))?
        .as_str()?;
    Some(message.trim().to_string())
}

/// Plain English for a runtime message the user cannot act on as written.
///
/// Only one qualifies today, and it is the cost of the version floor: the Mesh
/// ID is the hash of the policy, so a floor that differs from the one already
/// persisted describes a different Mesh and the engine refuses to start
/// (`mesh/node_requirements.rs:129-135`). Verified verbatim against the bundled
/// 0.76.2 runtime by changing the floor on an existing profile.
pub fn advice(reason: &str) -> Option<&'static str> {
    reason
        .contains("persisted mesh genesis policy does not match local owner or requirements")
        .then_some(
            "This machine already created a private Mesh under different settings, so Mesh will not reuse it. A new Mesh means everyone needs a new invite. To start one, remove ~/.mesh-llm/mesh-genesis-policy.json and choose Private again; your identity, models and config are not part of that file.",
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_mismatch_is_explained_and_nothing_else_is_guessed_at() {
        let fatal = "persisted mesh genesis policy does not match local owner or requirements";
        let said = advice(fatal).unwrap();
        assert!(said.contains("new invite"));
        assert!(!said.contains("  "));
        assert!(said.contains("mesh-genesis-policy.json"));
        assert!(advice("Owner identity is required but no keystore was found.").is_none());
        assert!(advice("").is_none());
    }

    const FATAL: &str = r#"{"event":"fatal","level":"fatal","fatal":"Owner identity is required but no keystore was found.","message":"Owner identity is required but no keystore was found."}"#;

    #[test]
    fn reports_the_fatal_line_not_the_last_line() {
        let text = format!("{FATAL}\n{{\"level\":\"info\",\"message\":\"shutting down\"}}\n");
        assert_eq!(
            reason_in(&text).unwrap(),
            "Owner identity is required but no keystore was found."
        );
    }

    #[test]
    fn ignores_errors_the_runtime_survived() {
        let text = "{\"level\":\"error\",\"message\":\"relay not connected\"}\n{\"level\":\"info\",\"message\":\"api ready\"}\n";
        assert_eq!(
            reason_in(text).unwrap(),
            "{\"level\":\"info\",\"message\":\"api ready\"}"
        );
    }

    #[test]
    fn falls_back_to_the_last_line_when_there_is_no_fatal() {
        assert_eq!(
            reason_in("plain crash output\n\n").unwrap(),
            "plain crash output"
        );
    }

    #[test]
    fn reports_the_engines_last_words_not_what_the_app_wrote_after_them() {
        let text = format!(
            "Tray model: none\n{LAST_WORDS}failed to load native runtime library ggml-base.dll\nMesh exited (exit code: 1). Open Chat shows startup details.\n"
        );
        assert_eq!(
            reason_in(&text).unwrap(),
            "failed to load native runtime library ggml-base.dll"
        );
    }

    #[test]
    fn a_full_log_starts_again_under_the_programs_that_write_it() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("mesh.log");
        let mut engine = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        writeln!(engine, "a long night").unwrap();
        assert!(!trim_above(root.path(), 100));
        assert!(trim_above(root.path(), 5));
        writeln!(engine, "morning").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "morning\n");
        assert_eq!(
            std::fs::read_to_string(root.path().join("mesh.log.old")).unwrap(),
            "a long night\n"
        );
    }

    #[test]
    fn nothing_to_say_about_an_empty_log() {
        assert!(reason_in("").is_none());
        assert!(reason_in("   \n\n").is_none());
    }

    #[test]
    fn reads_the_end_of_a_long_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesh.log");
        let filler = "{\"level\":\"info\",\"message\":\"noise\"}\n".repeat(4000);
        std::fs::write(&path, format!("{filler}{FATAL}\n")).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > TAIL);
        assert_eq!(
            reason(&path, 0).unwrap(),
            "Owner identity is required but no keystore was found."
        );
    }

    #[test]
    fn an_earlier_runs_fatal_is_not_this_runs_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesh.log");
        let earlier = format!("{FATAL}\n");
        std::fs::write(&path, &earlier).unwrap();
        let mark = earlier.len() as u64;
        assert!(reason(&path, mark).is_none());
        std::fs::write(&path, format!("{earlier}later output\n")).unwrap();
        assert_eq!(reason(&path, mark).unwrap(), "later output");
    }

    #[test]
    fn no_log_is_not_an_error() {
        assert!(reason(Path::new("/nonexistent/mesh.log"), 0).is_none());
    }
}
