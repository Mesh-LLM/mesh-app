//! Advanced: what most people never need, kept out of the way of the rest.
//! Every control here is something the engine really applies.
use super::*;
use gpui_kit::component::input::{Input, InputState};

/// The two port fields, and the saved values they were filled from.
pub(super) struct Ports {
    saved: (u16, u16),
    api: Entity<InputState>,
    console: Entity<InputState>,
}

fn memory_label(limit: Option<u16>) -> String {
    limit.map_or("Automatic".into(), |gb| format!("Up to {gb} GB"))
}

/// Two ports as typed, or what is wrong with them.
fn parse_ports(api: &str, console: &str) -> Result<(u16, u16), String> {
    let one = |text: &str| text.trim().parse::<u16>().ok().filter(|p| *p > 0);
    match (one(api), one(console)) {
        (Some(a), Some(c)) if a != c => Ok((a, c)),
        (Some(_), Some(_)) => Err("The two ports must be different.".into()),
        _ => Err("Enter ports between 1 and 65535.".into()),
    }
}

impl Panel {
    fn change(&mut self, action: panel_ipc::Action, cx: &mut Context<Self>) {
        if self.answer_first() {
            return;
        }
        let sent = match self.blocked() {
            Some(why) => Err(why.into()),
            None => panel_ipc::send_action(&self.root, &action),
        };
        self.after_sending(sent, cx);
        cx.notify();
    }

    fn save_ports(&mut self, cx: &mut Context<Self>) {
        let Some(ports) = &self.ports else { return };
        let (api, console) = (ports.api.read(cx).value(), ports.console.read(cx).value());
        match parse_ports(&api, &console) {
            Ok((api, console)) => self.change(panel_ipc::Action::SetPorts { api, console }, cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    /// The port fields, filled again whenever the saved ports change.
    fn port_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> &Ports {
        let saved = (self.state.api_port, self.state.console_port);
        if self.ports.as_ref().is_none_or(|p| p.saved != saved) {
            let mut field = |port: u16| {
                let input =
                    cx.new(|cx| InputState::new(window, cx).default_value(port.to_string()));
                // Typing decides whether Apply is offered.
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                input
            };
            self.ports = Some(Ports {
                saved,
                api: field(saved.0),
                console: field(saved.1),
            });
        }
        self.ports.as_ref().expect("filled above")
    }

    fn memory_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.state.memory_limit_gb;
        let choices: Vec<Option<u16>> = std::iter::once(None)
            .chain(self.state.memory_choices.iter().copied().map(Some))
            .collect();
        let panel = cx.entity().downgrade();
        Button::new("memory-limit")
            .ghost()
            .small()
            .label(format!("{} ▾", memory_label(selected)))
            .accessibility_label(format!("Memory limit, {}", memory_label(selected)))
            .disabled(self.state.busy)
            .dropdown_menu(move |mut menu, _, _| {
                for limit in choices.iter().copied() {
                    let panel = panel.clone();
                    menu = menu.item(
                        PopupMenuItem::new(memory_label(limit))
                            .checked(limit == selected)
                            .on_click(move |_, _, cx| {
                                let action = panel_ipc::Action::SetMemoryLimit(limit);
                                let _ = panel.update(cx, |p, cx| p.change(action, cx));
                            }),
                    );
                }
                menu
            })
    }

    pub(super) fn advanced_card(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Card {
        let busy = self.state.busy;
        let show_host = self.state.show_host;
        let activity = self.state.activity;
        let memory = self.memory_picker(cx).into_any_element();
        let ports = self.port_fields(window, cx);
        let saved = (ports.saved.0.to_string(), ports.saved.1.to_string());
        let (api, console) = (ports.api.clone(), ports.console.clone());
        let edited = api.read(cx).value().trim() != saved.0.as_str()
            || console.read(cx).value().trim() != saved.1.as_str();
        let line = |title: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(title)
        };
        let group = || div().flex().flex_col().gap_2();
        let click = |id: &'static str, text, act: &'static str| {
            action(id, text).on_click(cx.listener(move |p, _, _, cx| p.act(act, cx)))
        };
        let folder = self.state.models_folder.clone().map(|folder| {
            let chosen = self.state.models_folder_chosen;
            group()
                .child(
                    line("Models folder").child(
                        div()
                            .flex()
                            .gap_2()
                            .when(chosen, |d| {
                                let usual = click(
                                    "models-folder-usual",
                                    "Use the usual one",
                                    "models-folder-usual",
                                );
                                d.child(usual.disabled(busy))
                            })
                            .child(
                                click("models-folder", "Change…", "models-folder").disabled(busy),
                            ),
                    ),
                )
                .child(muted(palette, folder))
        });
        card(palette, "advanced", "")
            .gap_5()
            .child(
                group()
                    .child(line("Memory limit").child(
                        div().mr(px(-8.)).child(memory),
                    ))
                    .child(muted(
                        palette,
                        "Mesh picks and plans its model to fit within it.",
                    )),
            )
            .children(folder)
            .child(
                group()
                    .child(
                        switch(
                            "show-host",
                            format!("Show the name and GPU of {}", mesh_tray::THIS_COMPUTER),
                            show_host,
                        )
                        .disabled(busy)
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.change(panel_ipc::Action::SetShowHost(!show_host), cx)
                        })),
                    )
                    .child(muted(
                        palette,
                        "Other people on the mesh can see them. Off still shares.",
                    )),
            )
            .child(
                group()
                    .child(
                        line("API port").child(
                            Input::new(&api)
                                .id("api-port")
                                .aria_label("API port")
                                .w(rems(6.))
                                .disabled(busy),
                        ),
                    )
                    .child(
                        line("Console port").child(
                            Input::new(&console)
                                .id("console-port")
                                .aria_label("Console port")
                                .w(rems(6.))
                                .disabled(busy),
                        ),
                    )
                    .when(edited, |d| {
                        let apply = action("save-ports", "Apply ports")
                            .disabled(busy)
                            .on_click(cx.listener(|p, _, _, cx| p.save_ports(cx)));
                        d.child(div().flex().justify_end().child(apply))
                    })
                    .child(muted(
                        palette,
                        "Agents already set up need the new API port.",
                    )),
            )
            .child(
                group()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(click("console", "Console", "console"))
                            .child(click("config", "Engine config", "config"))
                            .child(click("log", "Log", "log")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(click("restart", "Restart Mesh", "restart").disabled(busy))
                            .child(click("reset", "Reset…", "reset")),
                    )
                    .child(muted(
                        palette,
                        "Changes here restart Mesh and stop running requests. Reset asks first, and keeps your wallet funds and models.",
                    )),
            )
            .when_some(activity, |d, a| {
                d.child(muted(
                    palette,
                    format!(
                        "{} tokens since launch · {} peers, {} sharing",
                        sats(a.output_tokens),
                        a.peers,
                        a.serving_peers
                    ),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    // Not `*`: gpui has a `test` macro of its own.
    use super::{memory_label, parse_ports};

    #[test]
    fn ports_are_checked_before_they_are_sent() {
        assert_eq!(parse_ports(" 9447", "3232 "), Ok((9447, 3232)));
        assert!(parse_ports("9447", "9447").is_err());
        for bad in ["", "0", "65536", "-1", "abc"] {
            assert!(parse_ports(bad, "3232").is_err(), "{bad}");
            assert!(parse_ports("9447", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn memory_menu_says_what_each_choice_does() {
        assert_eq!(memory_label(None), "Automatic");
        assert_eq!(memory_label(Some(12)), "Up to 12 GB");
    }
}
