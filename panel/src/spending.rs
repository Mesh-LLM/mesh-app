//! Inline spending consent: editing a limit never enables payments by itself.
use super::*;
use gpui_kit::component::input::{Input, InputState};

impl Panel {
    pub(super) fn save_spending(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.answer_first() {
            return;
        }
        if let Some(why) = self.blocked() {
            self.error = Some(why.into());
            cx.notify();
            return;
        }
        // The controls are off while the last change is checked.
        if self.state.spending_busy {
            return;
        }
        let limit = self
            .daily_limit
            .as_ref()
            .map(|v| v.read(cx).value().to_string())
            .unwrap_or_default();
        if enabled {
            if let Err(e) = mesh_tray::payments::sats_to_msat(&limit) {
                self.error = Some(format!("Enter a positive daily limit in whole sats: {e:?}"));
                cx.notify();
                return;
            }
        }
        let sent = panel_ipc::send_action(
            &self.root,
            &panel_ipc::Action::SetSpending {
                enabled,
                daily_limit_sats: limit,
            },
        );
        self.after_sending(sent, cx);
        cx.notify();
    }

    pub(super) fn spending_card(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Card {
        let st = self.state.clone();
        // Filled again when the saved limit changes. An empty field that was
        // drawn before Mesh answered would erase that limit.
        let saved = st.spending.as_ref().and_then(|p| p.daily_limit_msat);
        if self.daily_limit.is_none() || self.limit_shown != saved {
            let value = saved.map(|n| (n / 1000).to_string()).unwrap_or_default();
            self.daily_limit = Some(cx.new(|cx| InputState::new(window, cx).default_value(value)));
            self.limit_shown = saved;
        }
        let input = self.daily_limit.as_ref().expect("created above");
        let enabled = st.spending.as_ref().is_some_and(|p| p.enabled);
        let disabled = st.busy || st.spending_busy || st.spending.is_none();
        card(palette, "pay", "Pay for models")
            .child(
                switch("pay-enabled", "Allow paid models", enabled)
                    .disabled(disabled)
                    .on_click(cx.listener(move |p, _, _, cx| p.save_spending(!enabled, cx))),
            )
            .child(muted(
                palette,
                if enabled {
                    "Paid models are allowed within your daily allowance."
                } else {
                    "Off uses free models only. Adding funds never turns this on."
                },
            ))
            .child(div().child("Daily limit (sats · resets at midnight UTC)"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Input::new(input)
                            .id("daily-limit")
                            .w(px(180.))
                            .disabled(disabled),
                    )
                    .child(
                        action("save-limit", "Save limit")
                            .disabled(disabled)
                            .on_click(cx.listener(move |p, _, _, cx| p.save_spending(enabled, cx))),
                    ),
            )
            .when_some(st.spending.as_ref(), |d, p| {
                d.child(muted(
                    palette,
                    format!(
                        "Today: {} spent · {} remaining",
                        mesh_tray::payments::format_sats(p.spent_msat),
                        mesh_tray::payments::format_sats(p.remaining_msat)
                    ),
                ))
            })
            .child(muted(
                palette,
                "The limit stops new paid requests. Requests already running may finish above it.",
            ))
            .when(st.spending_busy, |d| {
                d.child(muted(palette, "Checking payment settings…"))
            })
            .when_some(st.spending_error.clone(), |d, e| d.child(div().child(e)))
            .child(div().child(match (st.wallet, st.balance_sats) {
                (true, Some(b)) => format!("Balance: {} sats{}", sats(b), usd(b, &st)),
                (true, None) => "Balance unavailable".into(),
                (false, _) => "No wallet yet. Add funds to set one up.".into(),
            }))
            .child(
                action("fund", "Add funds (QR)…")
                    .disabled(st.busy)
                    .on_click(cx.listener(|p, _, _, cx| p.act("pay:fund", cx))),
            )
    }
}
