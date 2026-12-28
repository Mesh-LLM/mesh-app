//! Keeps this PC awake while it is in the middle of something. Windows counts
//! the keyboard and the mouse, not a download or a busy processor, so it would
//! go to sleep during either. Nothing is asked for on other systems.
use std::time::{Duration, Instant};

/// Work that gets no further for this long is stuck, and no reason to stay
/// awake.
const STUCK: Duration = Duration::from_secs(15 * 60);

/// Windows ties the request to the thread that makes it: one thread must do all
/// the calls, and its end drops the request.
#[derive(Default)]
pub struct Awake {
    held: bool,
    /// What is being done and how far it is, and since when that has not moved.
    work: Option<(String, Instant)>,
}

impl Awake {
    /// `work` tells what is being done and how far it is, `None` that nothing
    /// is. The battery is not emptied for it.
    pub fn follow(&mut self, work: Option<String>) {
        let hold = self.moves(work, Instant::now()) && !crate::presence::on_battery();
        if hold != self.held {
            self.held = hold;
            imp::hold(hold);
        }
    }

    fn moves(&mut self, work: Option<String>, now: Instant) -> bool {
        if self.work.as_ref().map(|(seen, _)| seen) != work.as_ref() {
            self.work = work.map(|work| (work, now));
        }
        self.work
            .as_ref()
            .is_some_and(|(_, since)| now.duration_since(*since) < STUCK)
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };

    /// Returns what this thread asked for until now. The screen still goes off.
    pub fn hold(on: bool) -> u32 {
        let state = if on { ES_SYSTEM_REQUIRED } else { 0 };
        // SAFETY: takes flags only.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | state) }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn hold(_: bool) -> u32 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_moves_keeps_the_pc_awake_and_stuck_work_does_not() {
        let mut awake = Awake::default();
        let start = Instant::now();
        let work = |text: &str| Some(text.to_string());
        assert!(!awake.moves(None, start));
        assert!(awake.moves(work("1%"), start));
        assert!(awake.moves(work("1%"), start + STUCK - Duration::from_secs(1)));
        assert!(!awake.moves(work("1%"), start + STUCK));
        assert!(awake.moves(work("2%"), start + STUCK));
        assert!(!awake.moves(None, start + STUCK));
        assert!(awake.moves(work("2%"), start + STUCK * 3), "another one");
    }

    #[cfg(windows)]
    #[test]
    fn windows_is_asked_and_released() {
        use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
        imp::hold(true);
        assert_eq!(imp::hold(false), ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        assert_eq!(imp::hold(false), ES_CONTINUOUS);
    }
}
