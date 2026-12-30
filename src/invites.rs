//! One code, both directions.
//!
//! A Private Mesh here is requirement-aware, so its invite is a signed bearer
//! token: hand it to anyone, they paste it, and they are in — trusted by
//! everybody already in, with no reply, no approval and no list. Forwarding
//! works for the same reason, and a node that joined can only hand back the
//! token it was given, never mint a new one
//! (`mesh-llm-host-runtime/src/mesh/node_identity.rs:143-185`).
//!
//! So the tray needs exactly two actions, and neither of them is a ceremony:
//! share the code, or paste one.
use crate::{native, status, App};
use mesh_tray::settings::{self, Connection};

impl App {
    /// Share this node's invite on macOS; other platforms copy it.
    /// The same private-mesh, owner and child-PID guards apply everywhere.
    pub(crate) fn invite(&mut self) {
        let result = (|| {
            let token = self.mint_invite()?;
            // The engine takes a new identity at each start when it does not
            // share, and the invite of a Mesh leads to who started it.
            if self.started_this_mesh()
                && !self.serves
                && !native::confirm(
                    "This computer is not sharing",
                    "The invite will stop working when Mesh restarts here, or when this computer starts to share. For an invite that works for 24 hours, share first.",
                    "Invite anyway",
                )
            {
                return Ok(());
            }
            native::share_text(&token)?;
            Ok::<(), String>(())
        })();
        if let Err(e) = result {
            native::notice("Could not create an invite", &e);
        }
    }

    /// Mint (or re-share) this node's signed bearer invite.
    fn mint_invite(&mut self) -> Result<String, String> {
        if self.resetting || self.stopping.is_some() || self.pending_settings.is_some() {
            return Err("Wait for Mesh to finish restarting".into());
        }
        if !matches!(self.settings.connection, Connection::Private { .. }) {
            return Err(
                "Invites belong to a private Mesh. Choose Private first, then invite people."
                    .into(),
            );
        }
        // The status owner is the running child's verified identity. Using
        // it instead of unlocking the keystore keeps the promise of one
        // credential prompt per launch; the PID check below is what ties
        // the token to the child this app started.
        let owner = self
            .snapshot
            .private_owner
            .clone()
            .ok_or("Mesh is still getting ready. Try again when it says Ready.")?;
        let pid = self
            .child
            .as_ref()
            .ok_or("Start Private Mesh before inviting")?
            .id();
        status::private_invite(self.settings.console_port, pid, &owner)
    }

    fn started_this_mesh(&self) -> bool {
        matches!(
            self.settings.connection,
            Connection::Private { invite: None }
        )
    }

    /// The private Mesh that this computer started, while it runs.
    fn own_mesh(&self) -> Option<String> {
        (self.started_this_mesh() && self.child.is_some())
            .then(|| status::mesh_id(self.settings.console_port))
            .flatten()
    }

    /// Paste an invite and join. Nothing is sent back, so there is no second leg
    /// to remember and nothing for the other person to confirm.
    pub(crate) fn join(&mut self) {
        let result = (|| {
            if self.resetting || self.stopping.is_some() || self.pending_settings.is_some() {
                return Err("Wait for Mesh to finish restarting".into());
            }
            let Some(pasted) = native::prompt_card(
                "Join a private Mesh",
                if cfg!(windows) {
                    // No field there: see `native_portable::prompt_card`.
                    "Mesh joins with the invite you copied. This replaces your current Mesh selection and restarts Mesh. Your models and settings are kept."
                } else {
                    "Paste the invite you were sent. This replaces your current Mesh selection and restarts Mesh. Your models and settings are kept."
                },
                "Join",
            ) else {
                return Ok(());
            };
            let token = &settings::read_invite(&pasted)?;
            let mesh = settings::invited_to(token);
            // The engine cannot join itself: it would run alone, in no Mesh.
            if mesh.is_some() && mesh == self.own_mesh() {
                return Err(
                    "This is the invite to your own Mesh. Use it on the other computer.".into(),
                );
            }
            let profile = settings::mesh_profile()?;
            // A computer that was in this Mesh before comes back with the same
            // invite, however old.
            let known = self.settings.joins().contains(&token)
                || mesh
                    .is_some_and(|mesh| mesh_tray::private_reset::joined_before(&profile, &mesh));
            if !known && settings::expired(token, status::now_ms()) {
                return Err(
                    "This invite has expired: an invite works for 24 hours. Ask for a new one."
                        .into(),
                );
            }
            // Explicit joining replaces the prior mesh selection. Ordinary
            // startup keeps the saved selection for membership restoration.
            let mut next = self.settings.clone();
            next.accept_seed(token)?;
            mesh_tray::identity::establish(&profile)?;
            self.queue_settings(next);
            Ok::<(), String>(())
        })();
        if let Err(e) = result {
            native::notice("Could not join", &e);
        }
    }
}
