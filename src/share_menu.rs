//! Share-when control: the conditions that pause sharing without changing the
//! user's Share compute choice.
use mesh_tray::share_rules::{self, Gate, Readings, Sampler, ShareRules};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

/// How often the conditions are re-evaluated. Faster where games are looked
/// for: whoever starts one should not play the first minute beside a model.
const CHECK_EVERY: Duration =
    Duration::from_secs(if mesh_tray::gaming::SUPPORTED { 5 } else { 15 });

pub struct ShareControl {
    gate: Gate,
    rules_tx: Sender<ShareRules>,
    results: Receiver<Result<(), String>>,
    /// No full reading yet: the next one decides without debounce.
    first: bool,
}

impl ShareControl {
    pub fn new(rules: &ShareRules, root: &Path) -> Self {
        let (rules_tx, rules_rx) = mpsc::channel::<ShareRules>();
        let (tx, results) = mpsc::channel();
        let first = rules.clone();
        let root = root.to_path_buf();
        // Launch decides from what is read at once; the first full reading,
        // taken in the background, then decides without debounce.
        let gate = Gate::starting(share_rules::evaluate(&first, Readings::quick()));
        std::thread::spawn(move || {
            let mut sampler = Sampler::new(root);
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

    /// As if the conditions had just said this.
    #[cfg(test)]
    pub fn say(&mut self, result: Result<(), String>) {
        self.gate = Gate::starting(result);
    }

    /// Nothing but somebody at this computer pauses sharing.
    pub fn waits_for_you_to_leave(&self) -> bool {
        self.gate
            .status()
            .as_ref()
            .is_err_and(|why| why == share_rules::IN_USE)
    }

    /// Handle a `share:` click; returns the new rules to save, if any.
    pub fn click(&mut self, id: &str, current: &ShareRules) -> Option<ShareRules> {
        let next = current.after(id)?;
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

    /// Go by other rules from now on, as a launch does.
    pub fn replace(&mut self, rules: &ShareRules) {
        self.gate = Gate::starting(share_rules::evaluate(rules, Readings::quick()));
        self.first = true;
        while self.results.try_recv().is_ok() {}
        self.reset(rules);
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
