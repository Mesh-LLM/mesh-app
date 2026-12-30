//! Confirmed launcher changes and stop-before-save transactions.
use super::*;

impl App {
    pub(super) fn change_mode(&mut self, connection: settings::Connection) {
        if self.resetting
            || self.stopping.is_some()
            || self.pending_settings.is_some()
            || std::mem::discriminant(&self.settings.connection)
                == std::mem::discriminant(&connection)
        {
            return;
        }
        let leaving_joined_mesh = matches!(
            self.settings.connection,
            settings::Connection::Private { .. }
        ) && !self.settings.joins().is_empty();
        let (title, body) = if leaving_joined_mesh {
            (
                "Leave this private Mesh?",
                "Going Public forgets the invite that put you in it, and restarts Mesh. It does not remove you for anyone else: rejoining means pasting an invite again. Your identity, your models and your settings stay as they are.",
            )
        } else if matches!(connection, settings::Connection::Private { .. }) {
            (
                "Switch to Private?",
                "Restarts Mesh in a new private Mesh of your own. Invite people into it, or join theirs with an invite. Anyone who receives an invite can forward it.",
            )
        } else {
            // The engine takes a new identity each way.
            (
                "Share with anyone?",
                "Restarts Mesh in Public, where it serves whoever finds it. This ends your private Mesh: going back to Private starts a new one, and everybody needs a new invite.",
            )
        };
        if !native::confirm(title, body, "Change connection") {
            return;
        }
        if matches!(connection, settings::Connection::Private { .. }) {
            let profile = match settings::mesh_profile() {
                Ok(profile) => profile,
                Err(e) => {
                    native::notice("Could not set up Private", &e);
                    return;
                }
            };
            if let Err(e) = identity::establish(&profile) {
                native::notice("Could not set up Private", &e);
                return;
            }
        }
        let next = mesh_tray::reset::switching_to(&self.settings, connection);
        self.queue_settings(next);
    }

    pub(super) fn change_advanced(&mut self, action: mesh_tray::panel_ipc::Action) {
        let changed = mesh_tray::advanced::apply(&self.settings, &action, &self.memory_choices);
        let next = match changed {
            Ok(Some(next)) => next,
            Ok(None) => return,
            Err(e) => {
                self.action_error = Some(e);
                return;
            }
        };
        // A model picked by hand that no longer fits goes back to automatic,
        // so the panel never names a model that is not the one being shared.
        if self.app.model.is_some() && self.app.chosen_model(next.memory_limit_gb).is_none() {
            let mut app = self.app.clone();
            app.model = None;
            if let Err(e) = app.save(&self.root) {
                self.action_error = Some(format!("Could not save preferences: {e}"));
                return;
            }
            self.app = app;
        }
        self.queue_settings(next);
    }

    /// A model takes 3 to 18 GB, more than the system's drive often has left.
    pub(super) fn choose_models_folder(&mut self) {
        if self.resetting || self.stopping.is_some() || self.pending_settings.is_some() {
            return;
        }
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose where Mesh keeps its models")
            .pick_folder()
        else {
            return;
        };
        let now = mesh_tray::model_fetch::our_hub();
        if now.as_ref() == Some(&folder) {
            return;
        }
        if let Err(e) = mesh_tray::model_fetch::can_keep_in(&folder) {
            native::notice("Could not use this folder", &e);
            return;
        }
        let now = now.map_or_else(String::new, |now| now.display().to_string());
        let detail = format!(
            "{}\n\nMesh restarts, and downloads the model it needs to this folder. The ones you already have stay where they are:\n{now}",
            folder.display()
        );
        if native::confirm("Keep models here?", &detail, "Use this folder") {
            let mut next = self.settings.clone();
            next.models_folder = Some(folder);
            self.queue_settings(next);
        }
    }

    pub(super) fn queue_settings(&mut self, next: settings::Settings) {
        if self.resetting || self.stopping.is_some() || self.pending_settings.is_some() {
            return;
        }
        self.pending_settings = Some(next);
        self.open_when_ready = None;
        if let Some(child) = &mut self.child {
            match lifecycle::request_stop(child) {
                Ok(()) => self.stopping = Some(Instant::now()),
                Err(e) => {
                    self.error = Some(e);
                    self.pending_settings = None;
                    self.retire_private = false;
                }
            }
        } else {
            self.apply_pending();
        }
    }

    pub(super) fn apply_pending(&mut self) {
        if let Some(next) = self.pending_settings.take() {
            let saved = if self.retire_private {
                self.retire_private = false;
                self.finish_private_reset(&next)
            } else if next == self.settings {
                // A plain restart, which nobody may be there to repeat: a file
                // that is held for a moment must not leave Mesh off.
                Ok(())
            } else {
                next.save(&self.root)
            };
            match saved {
                Ok(()) => {
                    // Only Reset changes them here.
                    if self.settings.share_rules != next.share_rules {
                        self.share.replace(&next.share_rules);
                    }
                    self.settings = next;
                    self.snapshot = status::Snapshot::default();
                    self.error = None;
                    // A new choice is not one more failure in a row.
                    self.restarts = 0;
                    self.start();
                }
                Err(e) => {
                    self.error = Some(format!("Could not save connection or finish reset: {e}. No replacement engine started."));
                }
            }
        }
    }

    fn finish_private_reset(&self, next: &settings::Settings) -> Result<(), String> {
        Engine::verify_restart_safe()?;
        let profile = mesh_tray::private_reset::validate_default_profile()?;
        mesh_tray::private_reset::ensure_no_runtime()?;
        mesh_tray::private_reset::retire(&profile, &self.root)?;
        next.save(&self.root)?;
        mesh_tray::private_reset::finish(&self.root)
    }

    pub(super) fn reset_settings(&mut self) {
        if self.resetting || self.stopping.is_some() || self.pending_settings.is_some() {
            return;
        }
        let confirmed = native::confirm(
            "Reset settings?",
            "Stops this app’s engine and interrupts active requests.\n\n• Restores Public, Share Compute ON, ports 3232/9447 and the other Advanced settings. Public discovery and model downloads may resume.\n• Turns paying/charging OFF; clears allowance and model prices. Requires a healthy engine to verify this.\n• Retires private membership and policy. Your next private Mesh requires new invitations; old members may continue their old Mesh, not enter your new one. Public remains open to everyone.\n• Keeps owner credentials, wallet funds/history/settlements, engine config, models and logs.\n\nKeep other apps using this Mesh profile stopped. If shutdown fails, quit and reopen Mesh before retrying.",
            "Reset settings",
        );
        self.reset_if_confirmed(confirmed);
    }

    /// Reset keeps the models, so it keeps where they are.
    fn settings_after_reset(&self) -> settings::Settings {
        settings::Settings {
            models_folder: self.settings.models_folder.clone(),
            ..Default::default()
        }
    }

    fn reset_if_confirmed(&mut self, confirmed: bool) {
        if !confirmed {
            return;
        }
        if mesh_tray::private_reset::pending(&self.root) && self.child.is_none() {
            self.retire_private = true;
            self.queue_settings(self.settings_after_reset());
            return;
        }
        let ours = self.settings.console_port;
        if let Err(error) = mesh_tray::private_reset::validate_default_profile()
            .and_then(|_| mesh_tray::private_reset::ensure_no_other_runtime(ours))
        {
            native::notice("Reset unavailable", &error);
            return;
        }
        let Some(target) = self.pay_target() else {
            native::notice("Reset unavailable", "The owned Mesh engine must be ready so paying and charging can be disabled and verified. No tray settings were reset. Quit and reopen Mesh if startup failed.");
            return;
        };
        match self.pay.begin_reset(target) {
            Ok(()) => self.resetting = true,
            Err(error) => native::notice("Reset unavailable", &error),
        }
    }

    pub(super) fn complete_reset(&mut self, result: Result<(), String>) {
        self.resetting = false;
        match result {
            Ok(()) if self.child.is_none() => {
                self.error = Some("Engine exited during payment reset; private state was not retired. Quit and reopen Mesh.".into());
            }
            Ok(()) => {
                // The next engine is told the prices kept here.
                let free = self.app.free_of_charge();
                self.action_error = free
                    .save(&self.root)
                    .err()
                    .map(|e| format!("Could not save that models are free now: {e}"));
                self.app = free;
                self.retire_private = true;
                self.queue_settings(self.settings_after_reset());
            },
            Err(error) => native::notice("Reset incomplete", &format!("{error}. Some payment preferences may already have changed. Tray settings were not reset; wallet funds and history were not erased. Check Payments and try Reset again.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_cancel_preserves_settings_and_does_not_stop_engine() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.settings.accept_seed("saved-mesh").unwrap();
        app.settings.save(root.path()).unwrap();
        let before = std::fs::read(root.path().join("launcher.json")).unwrap();
        let (engine, mut stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.reset_if_confirmed(false);
        assert!(stop.try_recv().is_err());
        assert!(app.pending_settings.is_none());
        assert_eq!(
            std::fs::read(root.path().join("launcher.json")).unwrap(),
            before
        );
    }

    #[test]
    fn reset_leaves_no_price_and_sharing_goes_by_the_usual_rules_again() {
        use mesh_tray::app_config::LADDER;
        use mesh_tray::share_rules::{evaluate, Readings};
        let root = tempfile::tempdir().unwrap();
        // Hours that never include the current one.
        let minute = Readings::quick().minute.unwrap();
        let mut settings = settings::Settings::default();
        settings.share_rules.hours_on = true;
        settings.share_rules.hours.start = (minute + 120) % 1440;
        settings.share_rules.hours.end = (minute + 180) % 1440;
        let mut app = App::new(root.path().into(), settings);
        assert!(!app.share.allows());
        let model = LADDER[0].model;
        assert!(app.app.price_for(model).is_some());

        let (engine, _stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.complete_reset(Ok(()));
        for app in [
            &app.app,
            &mesh_tray::app_config::AppConfig::load(root.path()),
        ] {
            assert_eq!(app.price_for(model), None);
        }

        let rules = app.pending_settings.take().unwrap().share_rules;
        app.share.replace(&rules);
        // Whatever else this machine is doing, the hours no longer matter.
        assert_eq!(
            app.share.allows(),
            evaluate(&rules, Readings::quick()).is_ok()
        );
    }

    #[test]
    fn reset_keeps_the_models_folder_and_a_missing_one_is_noticed() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        let settings = settings::Settings {
            models_folder: Some(models.clone()),
            share_compute: false,
            ..Default::default()
        };
        let app = App::new(root.path().into(), settings);
        let after = app.settings_after_reset();
        assert_eq!(after.models_folder.as_ref(), Some(&models));
        assert!(after.share_compute);
        assert!(app.models_folder_is_gone());
        std::fs::create_dir(&models).unwrap();
        assert!(!app.models_folder_is_gone());
        let usual = App::new(root.path().into(), settings::Settings::default());
        assert!(!usual.models_folder_is_gone());
    }

    #[test]
    fn reset_queues_all_defaults_but_waits_for_owned_engine_exit() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = settings::Settings::default();
        settings.accept_seed("saved-mesh").unwrap();
        settings.share_compute = false;
        settings.api_port = 4242;
        settings.console_port = 4243;
        settings.save(root.path()).unwrap();
        let before = std::fs::read(root.path().join("launcher.json")).unwrap();
        let mut app = App::new(root.path().into(), settings);
        let (engine, mut stop, _done) = Engine::fixture();
        app.child = Some(engine);
        app.complete_reset(Ok(()));
        assert_eq!(stop.try_recv(), Ok(()));
        let pending = app.pending_settings.as_ref().unwrap();
        assert_eq!(
            serde_json::to_value(pending).unwrap(),
            serde_json::to_value(settings::Settings::default()).unwrap()
        );
        assert_eq!(
            std::fs::read(root.path().join("launcher.json")).unwrap(),
            before
        );
        assert_eq!(app.settings.joins().len(), 1);
        assert!(app.child.is_some());
    }
}

#[cfg(test)]
mod delayed_stop_tests {
    use super::*;

    #[test]
    fn failed_shutdown_never_applies_reset_or_restarts() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.polling = true;
        let (engine, _stop, done) = Engine::fixture();
        app.child = Some(engine);
        app.pending_settings = Some(settings::Settings::default());
        app.retire_private = true;
        app.stopping = Some(Instant::now());
        done.send(Err("shutdown timed out".into())).unwrap();
        app.tick();
        assert!(app.child.is_none());
        assert!(app.pending_settings.is_none());
        assert!(!app.retire_private);
        assert!(!root.path().join("launcher.json").exists());
        assert!(app
            .error
            .as_deref()
            .unwrap()
            .contains("Shutdown was not verified"));
    }

    #[test]
    fn quit_during_transition_cancels_restart_and_waits_for_exit() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.polling = true;
        let (engine, _stop, done) = Engine::fixture();
        app.child = Some(engine);
        app.pending_settings = Some(settings::Settings::default());
        app.retire_private = true;
        app.stopping = Some(Instant::now());
        app.quit();
        assert!(app.pending_settings.is_none());
        assert!(!app.retire_private);
        assert!(!app.exit);
        done.send(Ok(())).unwrap();
        app.tick();
        assert!(app.exit);
        assert!(!root.path().join("launcher.json").exists());
    }

    #[test]
    fn slow_stop_keeps_pending_change_until_completion() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(root.path().into(), settings::Settings::default());
        app.polling = true;
        let (engine, _stop, done) = Engine::fixture();
        app.child = Some(engine);
        app.pending_settings = Some(settings::Settings {
            share_compute: false,
            ..Default::default()
        });
        app.stopping = Some(Instant::now() - Duration::from_secs(25));
        app.tick();
        assert!(app.stopping.is_some());
        assert!(app.pending_settings.is_some());
        // Force save failure, so completion cannot launch any real runtime.
        std::fs::create_dir(root.path().join("launcher.json")).unwrap();
        done.send(Ok(())).unwrap();
        app.tick();
        assert!(app.child.is_none());
        assert!(app.error.as_deref().unwrap().contains("Could not save"));
        assert!(!app.exit);
    }
}
