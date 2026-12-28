//! Windows shuts down, restarts, or signs this person out.
//!
//! It then ends every program at once. An engine that goes that way says
//! nothing to its mesh, and for most of a minute the others keep sending it
//! requests that nobody answers. Asked to stop, it is gone within two seconds.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::SetProcessShutdownParameters;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG,
    WM_ENDSESSION, WNDCLASSW,
};

/// How long to hold Windows while the engine stops. It ends a program that
/// takes more than 5 seconds.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 4 });

static ENDING: AtomicBool = AtomicBool::new(false);

/// Whether the session is ending: time to quit.
pub fn ending() -> bool {
    ENDING.load(Ordering::Relaxed)
}

/// Listen for the end of the session from now on. Best effort: without it the
/// engine ends as it would in a power cut.
pub fn watch() {
    open();
}

/// Have Windows end this process after the ordinary ones, so the engine is
/// still there to be stopped by the app.
pub fn end_after_the_app() {
    // Programs start at 0x280, and the highest go first.
    // SAFETY: a plain Win32 call on this process.
    unsafe { SetProcessShutdownParameters(0x200, 0) };
}

/// A window nobody sees, on a thread of its own: Windows only tells windows,
/// and the tray's own does not pass this message on.
fn open() -> Option<isize> {
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let class = windows_sys::w!("MeshSessionEnd");
        // SAFETY: the class and its name outlive the window, which lives and
        // gets its messages on this thread; null means "none" everywhere here.
        unsafe {
            let mut kind: WNDCLASSW = std::mem::zeroed();
            kind.lpfnWndProc = Some(on_message);
            kind.lpszClassName = class;
            RegisterClassW(&kind);
            let none = std::ptr::null_mut();
            let nothing = std::ptr::null();
            let window = CreateWindowExW(0, class, class, 0, 0, 0, 0, 0, none, none, none, nothing);
            let _ = tell.send((!window.is_null()).then_some(window as isize));
            let mut message: MSG = std::mem::zeroed();
            while !window.is_null() && GetMessageW(&mut message, none, 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    });
    told.recv().ok().flatten()
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Zero when another program refused, and the session goes on.
    if message == WM_ENDSESSION && wparam != 0 {
        ENDING.store(true, Ordering::Relaxed);
        // The app quits meanwhile, and this thread goes with it.
        std::thread::sleep(PATIENCE);
        return 0;
    }
    // SAFETY: what Windows gave this window goes back to Windows unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_QUERYENDSESSION};

    #[test]
    fn the_end_of_the_session_is_heard_and_never_refused() {
        let window = open().expect("a hidden window");
        // SAFETY: our own window, alive for the whole test.
        let send = |message, wparam| unsafe { SendMessageW(window as HWND, message, wparam, 0) };
        assert_ne!(send(WM_QUERYENDSESSION, 0), 0);
        send(WM_ENDSESSION, 0);
        assert!(!ending());
        send(WM_ENDSESSION, 1);
        assert!(ending());
    }
}
