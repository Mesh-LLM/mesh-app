//! Keeps this PC awake while it is in the middle of something. Windows counts
//! the keyboard and the mouse, not a download or a busy processor, so it would
//! go to sleep during either. Nothing is asked for on other systems.
use std::time::{Duration, Instant};

/// Whether this PC can be kept awake at all.
pub const SUPPORTED: bool = cfg!(windows);

/// Work that gets no further for this long is stuck, and no reason to stay
/// awake.
const STUCK: Duration = Duration::from_secs(15 * 60);

/// Sharing stops for a moment when the engine restarts with a change. A PC
/// nobody has touched for hours would go to sleep right then.
const RESTART: Duration = Duration::from_secs(2 * 60);

/// Windows ties the request to the thread that makes it: one thread must do all
/// the calls, and its end drops the request.
#[derive(Default)]
pub struct Awake {
    held: bool,
    /// What is being done and how far it is, and since when that has not moved.
    work: Option<(String, Instant)>,
    /// When the user last wanted this PC on.
    stay: Option<Instant>,
}

impl Awake {
    /// `work` tells what is being done and how far it is, `None` that nothing
    /// is. `stay`: the user wants this PC on now, whatever it does. The battery
    /// is not emptied for either.
    pub fn follow(&mut self, work: Option<String>, stay: bool) {
        let now = Instant::now();
        let hold =
            (self.moves(work, now) | self.stays(stay, now)) && !crate::presence::on_battery();
        if hold != self.held {
            self.held = hold;
            imp::hold(hold);
        }
    }

    fn stays(&mut self, stay: bool, now: Instant) -> bool {
        if stay {
            self.stay = Some(now);
        }
        self.stay
            .is_some_and(|last| now.duration_since(last) < RESTART)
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

    #[test]
    fn a_pc_that_stays_on_does_so_through_a_restart_of_the_engine() {
        let mut awake = Awake::default();
        let start = Instant::now();
        assert!(!awake.stays(false, start));
        assert!(awake.stays(true, start));
        assert!(awake.stays(false, start + RESTART - Duration::from_secs(1)));
        assert!(!awake.stays(false, start + RESTART));
        assert!(awake.stays(true, start + RESTART * 2));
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
