//! Standard streams of the engine process, which Windows treats its own way.
//!
//! The engine asks command-line tools (nvidia-smi, PowerShell) about the
//! hardware. This binary has no console of its own, so each of those tools
//! would open a black window for a moment. One hidden console, shared by all
//! of them, keeps the screen still.
use std::fs::File;
use std::os::windows::io::{FromRawHandle, IntoRawHandle};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;
use windows_sys::Win32::System::Console::{
    AttachConsole, GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Attach this process to a console nobody sees. Best effort: without it the
/// engine works the same, with windows that flash.
pub fn attach_hidden() {
    // Windows only gives a hidden console to a console program, so borrow one
    // from a helper. It lives as long as any process is attached, so the
    // helper can go right after.
    let Ok(mut helper) = Command::new("cmd.exe")
        .args(["/d", "/k"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    else {
        return;
    };
    // The tray's pipe and log must stay the standard handles.
    let streams = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    // SAFETY: plain Win32 calls on this process's own standard handles.
    let ours = streams.map(|id| unsafe { GetStdHandle(id) });
    for _ in 0..50 {
        // SAFETY: the id is the live helper owned by this function.
        if unsafe { AttachConsole(helper.id()) } != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    for (id, handle) in streams.into_iter().zip(ours) {
        // SAFETY: restores the handle read above for the same stream.
        unsafe { SetStdHandle(id, handle) };
    }
    let _ = helper.kill();
    let _ = helper.wait();
}

/// The tray's pipe, taken out of this process's standard input.
///
/// A read waiting on a Windows pipe holds up every other call on that pipe,
/// even "is this a terminal?", which the engine asks while it starts. The watch
/// for the tray's exit is such a read: left on standard input, it would keep
/// the engine from ever starting.
pub fn take_stdin() -> std::io::Result<File> {
    let nothing = File::open("NUL")?;
    // SAFETY: the pipe leaves the standard handles, so this file is its only
    // owner, and standard input gets a handle that is never closed.
    unsafe {
        let pipe = File::from_raw_handle(GetStdHandle(STD_INPUT_HANDLE));
        SetStdHandle(STD_INPUT_HANDLE, nothing.into_raw_handle());
        Ok(pipe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{IsTerminal, Read};

    const CHILD: &str = "MESH_TRAY_TEST_STDIN_CHILD";

    /// Runs itself again with a pipe that stays open, as the tray does.
    #[test]
    fn the_engine_can_look_at_its_input_while_the_tray_is_watched() {
        if std::env::var_os(CHILD).is_some() {
            let mut tray = take_stdin().unwrap();
            std::thread::spawn(move || tray.read_to_end(&mut Vec::new()));
            std::thread::sleep(Duration::from_millis(300));
            assert!(!std::io::stdin().is_terminal());
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "windows_console::tests::the_engine_can_look_at_its_input_while_the_tray_is_watched"])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let answered = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            child.try_wait().unwrap()
        });
        let _ = child.kill();
        assert!(answered.is_some_and(|status| status.success()));
    }
}
