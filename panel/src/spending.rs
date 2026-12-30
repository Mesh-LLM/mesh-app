//! Inline spending consent: editing a limit never enables payments by itself.
use super::*;
use gpui_kit::component::input::{Input, InputState};
use mesh_tray::panel_ipc::{Invoice, CLOSE_INVOICE, FUND};

/// The side of the QR code, before it is fitted to whole pixels.
const QR: f32 = 260.;

/// How long an invoice can still be paid; `None` once it cannot.
fn time_left(expires_at_ms: u64, now_ms: u64) -> Option<String> {
    let minutes = expires_at_ms.checked_sub(now_ms).filter(|ms| *ms > 0)? / 60_000;
    Some(match minutes {
        0 => "less than a minute".into(),
        1..=119 => format!("{minutes} min"),
        _ => format!("{} h", minutes / 60),
    })
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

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
                            .w(rems(11.25))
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
            .map(|d| {
                if cfg!(target_os = "macos") {
                    d.child(
                        action("fund", "Add funds (QR)…")
                            .disabled(st.busy)
                            .on_click(cx.listener(|p, _, _, cx| p.act("pay:fund", cx))),
                    )
                } else {
                    self.fund_form(d, palette, window, cx)
                }
            })
    }

    /// The amount to add, where there is no native dialog to ask for it.
    fn fund_form(
        &mut self,
        card: Card,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Card {
        let input = self
            .fund_sats
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)));
        let funding = &self.state.funding;
        let disabled = self.state.busy || funding.working.is_some();
        card.child(div().child("Add funds (sats, or blank to let the payer choose)"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Input::new(input)
                            .id("fund-sats")
                            .w(rems(11.25))
                            .disabled(disabled),
                    )
                    .child(
                        action("fund", "Create invoice")
                            .disabled(disabled)
                            .on_click(cx.listener(|p, _, _, cx| {
                                let sats = p.fund_sats.as_ref().map(|i| i.read(cx).value());
                                let sats = sats.unwrap_or_default();
                                p.act(&format!("{FUND}{}", sats.trim()), cx);
                            })),
                    ),
            )
            .children(
                funding
                    .working
                    .clone()
                    .map(|working| muted(palette, working)),
            )
            .children(funding.note.clone().map(|note| div().child(note)))
            .when(!self.state.wallet && funding.working.is_none(), |d| {
                d.child(muted(
                    palette,
                    "The first time, Mesh installs a Lightning wallet for you and restarts.",
                ))
            })
    }

    /// The invoice to pay, in place of the rest of the section until it is done
    /// with.
    pub(super) fn invoice_card(
        &mut self,
        invoice: &Invoice,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Card {
        let st = &self.state;
        let done = action("close-invoice", "Done").on_click(cx.listener(|p, _, _, cx| {
            p.fund_sats = None;
            p.act(CLOSE_INVOICE, cx);
        }));
        if let Some(received) = invoice.received_msat {
            let received = received / 1000;
            return card(palette, "funds", "Add funds")
                .child(div().child(format!(
                    "Received {} sats{}.",
                    sats(received),
                    usd(received, st)
                )))
                .child(div().flex().child(done));
        }
        let amount = invoice.amount_msat.map_or_else(
            || "Any amount, the payer chooses".into(),
            |msat| format!("{} sats{}", sats(msat / 1000), usd(msat / 1000, st)),
        );
        let Some(left) = time_left(invoice.expires_at_ms, now_ms()) else {
            return card(palette, "funds", "Add funds")
                .child(div().child("This invoice has expired. Nothing was received."))
                .children(st.funding.note.clone().map(|note| div().child(note)))
                .child(div().flex().child(done));
        };
        let note = st.funding.note.clone().unwrap_or_else(|| {
            "Waiting for the payment. Mesh says so here once it arrives.".into()
        });
        let copied = self
            .copied
            .is_some_and(|(what, at)| what == "invoice" && at.elapsed() < COPIED);
        let bolt11 = invoice.bolt11.clone();
        let code = self.qr_code(&invoice.bolt11, window.scale_factor());
        card(palette, "funds", "Add funds")
            .child(div().child(format!("{amount} · expires in {left}")))
            .children(code.map(|(code, side)| {
                // White in both themes: phones look for dark on light.
                let code = div()
                    .bg(rgb(0xffffff))
                    .rounded(px(10.))
                    .child(img(code).size(side));
                div().flex().justify_center().child(code)
            }))
            .child(
                div()
                    .flex()
                    .justify_center()
                    .gap_2()
                    .child(
                        action(
                            "copy-invoice",
                            if copied { "Copied" } else { "Copy invoice" },
                        )
                        .on_click(
                            cx.listener(move |p, _, _, cx| p.copy("invoice", bolt11.clone(), cx)),
                        ),
                    )
                    .child(done),
            )
            .child(div().child(note))
            .child(muted(
                palette,
                "Scan it with any Lightning wallet, or an exchange that supports Lightning withdrawals. Do not send on-chain bitcoin.",
            ))
    }

    /// The code of this invoice at a whole number of pixels per module, and the
    /// side it then has. Kept: each new image stays in video memory.
    fn qr_code(&mut self, bolt11: &str, scale: f32) -> Option<(QrImage, Pixels)> {
        let room = (QR * scale) as u32;
        if !self
            .qr
            .as_ref()
            .is_some_and(|(of, at, ..)| of == bolt11 && *at == room)
        {
            let uri = mesh_tray::qr::lightning_uri(bolt11);
            let (side, grey) = mesh_tray::qr::fitting(&uri, room).ok()?;
            let ink: Vec<u8> = grey.iter().map(|light| 255 - light).collect();
            self.qr = Some((bolt11.into(), room, side, mask(&ink, side, 0x000000)));
        }
        let (_, _, side, code) = self.qr.as_ref()?;
        Some((code.clone(), px(*side as f32 / scale)))
    }
}

#[cfg(test)]
mod tests {
    // Not `*`: gpui has a `test` macro of its own.
    use super::time_left;

    #[test]
    fn an_invoice_says_how_long_it_can_be_paid() {
        let minute = 60_000;
        let left = |ms: u64| time_left(10 * minute + ms, 10 * minute);
        assert_eq!(left(59 * minute).as_deref(), Some("59 min"));
        assert_eq!(left(30_000).as_deref(), Some("less than a minute"));
        assert_eq!(left(24 * 60 * minute).as_deref(), Some("24 h"));
        assert_eq!(left(0), None);
        assert_eq!(time_left(0, minute), None);
    }
}
