//! Share-when control: time-of-day and busy-Mac conditions that pause
//! sharing without changing the user's Share compute choice.
use mesh_tray::share_rules::{self, Gate, Readings, Sampler, ShareRules};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

/// How often the conditions are re-evaluated.
const CHECK_EVERY: Duration = Duration::from_secs(15);

pub struct ShareControl {
    gate: Gate,
    rules_tx: Sender<ShareRules>,
    results: Receiver<Result<(), String>>,
    /// No full reading yet: the next one decides without debounce.
    first: bool,
}

impl ShareControl {
    pub fn new(rules: &ShareRules) -> Self {
        let (rules_tx, rules_rx) = mpsc::channel::<ShareRules>();
        let (tx, results) = mpsc::channel();
        let first = rules.clone();
        // Launch decides from the clock alone; the first full reading, taken
        // at once in the background, then decides without debounce.
        let mut sampler = Sampler::default();
        let gate = Gate::starting(share_rules::evaluate(&first, Readings::clock()));
        std::thread::spawn(move || {
            let mut rules = first;
            loop {
                let now = sampler.sample(&rules);
                let decided = share_rules::evaluate(&rules, now);
                sampler.set_sharing(decided.is_ok());
                if tx.send(decided).is_err() {
                    return;
                }
                match rules_rx.recv_timeout(CHECK_EVERY) {
                    Ok(next) => rules = next,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                while let Ok(next) = rules_rx.try_recv() {
                    rules = next;
                }
            }
        });
        Self {
            gate,
            rules_tx,
            results,
            first: true,
        }
    }

    pub fn allows(&self) -> bool {
        self.gate.allows()
    }

    /// Handle a `share:` click; returns the new rules to save, if any.
    pub fn click(&mut self, id: &str, current: &ShareRules) -> Option<ShareRules> {
        let mut next = current.clone();
        match id {
            "share:yield" => next.yield_busy = !next.yield_busy,
            "share:hours" => next.hours_on = !next.hours_on,
            // From the panel's inline controls: set the window directly.
            _ if id.starts_with("share:hours=") => {
                next.hours = share_rules::parse_hours(&id["share:hours=".len()..]).ok()?;
                next.hours_on = true;
            }
            _ => return None,
        }
        let _ = self.rules_tx.send(next.clone());
        Some(next)
    }

    /// Drain background checks; returns true when share/pause flipped.
    pub fn tick(&mut self) -> bool {
        let mut flipped = false;
        while let Ok(result) = self.results.try_recv() {
            if std::mem::take(&mut self.first) {
                let was = self.gate.allows();
                self.gate = Gate::starting(result);
                flipped |= was != self.gate.allows();
            } else {
                flipped |= self.gate.observe(result);
            }
        }
        flipped
    }

    /// Rules changed by a click (or a failed save): re-sync checks and sampler.
    pub fn reset(&mut self, rules: &ShareRules) {
        let _ = self.rules_tx.send(rules.clone());
    }

    /// One line for the panel: sharing now, or why it is paused.
    pub fn status_text(&self, rules: &ShareRules, user_sharing: bool) -> String {
        match (user_sharing, self.gate.status()) {
            (false, _) => "Sharing is off".to_string(),
            (true, Ok(())) if rules.any() => "Sharing now".to_string(),
            (true, Ok(())) => "Sharing whenever Mesh runs".to_string(),
            (true, Err(reason)) => reason.clone(),
        }
    }
}
