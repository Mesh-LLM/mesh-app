//! Mesh panel, opened from the tray: every control in one window. The tray
//! owns the engine; the panel sends it actions (`panel_ipc::send`) and shows
//! the state it publishes. Model and price are the app's own preferences in
//! `mesh-app.toml`, applied by the tray.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use gpui_kit::base::motion::{transition, Easing, MotionReveal, Transition};
use gpui_kit::base::ElementExt;
use gpui_kit::component::{
    button::{Button, ButtonGroup, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
    Disableable, Selectable, Sizable,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mesh_tray::app_config::{self, AppConfig, Price, FREE, LADDER};
use mesh_tray::panel_ipc::{self, State};
use mesh_tray::settings;
use std::path::PathBuf;
use std::time::Duration;
mod advanced;
mod spending;

/// The brand is ink on paper, or paper on ink: no accent colour.
#[derive(Clone, Copy)]
struct Palette {
    bg: u32,
    text: u32,
    muted: u32,
    /// Hairlines between sections.
    line: u32,
    /// Borders of fields and buttons, and switches that are off: 3:1 or more
    /// against `bg`.
    control: u32,
    hover: u32,
}
impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: 0x000000,
                text: 0xffffff,
                muted: 0x8f8f8f,
                line: 0x242424,
                control: 0x5e5e5e,
                hover: 0x141414,
            }
        } else {
            Self {
                bg: 0xffffff,
                text: 0x000000,
                muted: 0x666666,
                line: 0xe4e4e4,
                control: 0x8c8c8c,
                hover: 0xf2f2f2,
            }
        }
    }
}

/// Everything that is not needed every day, folded away.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Rules,
    Agent,
    Payments,
    Advanced,
}

struct Panel {
    root: PathBuf,
    daily_limit: Option<Entity<gpui_kit::component::input::InputState>>,
    fund_sats: Option<Entity<gpui_kit::component::input::InputState>>,
    /// The invoice it was drawn from, for how many pixels, its side, the image.
    qr: Option<(String, u32, u32, QrImage)>,
    /// The saved limit the field was filled with, in msat.
    limit_shown: Option<u64>,
    ports: Option<advanced::Ports>,
    state: State,
    app: AppConfig,
    auto: Option<&'static str>,
    error: Option<String>,
    /// What was clicked is shown at once. Until Mesh has taken these commands,
    /// counted as it counts them, what it says is older than the panel.
    sent: Option<(u64, std::time::Instant)>,
    /// Mode just picked (private?), shown at once until saved or cancelled.
    picked: Option<(bool, u64)>,
    preview: bool,
    /// When the mark began to come together; `None` plays it on next draw.
    opened: Option<std::time::Instant>,
    /// The one section unfolded below the main controls, if any.
    open: Option<Section>,
    /// Frames left in which the view follows the section being unfolded.
    follow: u8,
    /// What was last copied, shown as a confirmation for a few seconds.
    copied: Option<(&'static str, std::time::Instant)>,
}

impl Panel {
    fn preview() -> Self {
        let mut state = State {
            status: "Connected · ready to chat".into(),
            public: true,
            sharing: true,
            share_status: "Sharing enabled · serving Gemma 4 12B".into(),
            serving: Some("Gemma 4 12B".into()),
            activity: Some(mesh_tray::status::Activity {
                output_tokens: 21_600,
                completed: 36,
                peers: 12,
                serving_peers: 7,
                ..Default::default()
            }),
            api_port: 9447,
            console_port: 3232,
            memory_choices: vec![8, 12, 16, 24],
            models_folder: cfg!(not(target_os = "macos")).then(|| r"D:\Mesh models".into()),
            models_folder_chosen: true,
            show_host: true,
            at_login: cfg!(windows).then_some(false),
            spending: Some(panel_ipc::Spending::default()),
            automatic_model: Some(LADDER[1].model.into()),
            available_models: LADDER[1..].iter().map(|r| r.model.into()).collect(),
            ..Default::default()
        };
        if std::env::var("MESH_PANEL_PREVIEW_LONG_STATUS").as_deref() == Ok("1") {
            state.status = "Mesh is still stopping. App remains open and will finish the requested change when shutdown completes. No other processes were stopped.".into();
        }
        if let Some(a) = state
            .activity
            .as_mut()
            .filter(|_| std::env::var("MESH_PANEL_PREVIEW_WORKING").as_deref() == Ok("1"))
        {
            a.active = 2;
            a.tps_tenths = Some(1_660);
        }
        state.update = std::env::var("MESH_PANEL_PREVIEW_UPDATE").as_deref() == Ok("1");
        if std::env::var("MESH_PANEL_PREVIEW_OFF").as_deref() == Ok("1") {
            state.sharing = false;
            state.serving = None;
            state.share_status = "Sharing is off".into();
        }
        if std::env::var("MESH_PANEL_PREVIEW_INVOICE").as_deref() == Ok("1") {
            state.funding.invoice = Some(panel_ipc::Invoice {
                // Made up, as long as a real one.
                bolt11: format!("lnbc50u1p{}", "0preview".repeat(38)),
                amount_msat: Some(5_000_000),
                expires_at_ms: spending::now_ms() + 3_599_000,
                received_msat: None,
            });
        }
        if std::env::var("MESH_PANEL_PREVIEW_STOPPED").as_deref() == Ok("1") {
            state.stopped = true;
            state.serving = None;
            state.activity = None;
            state.status = "Port 3232 is already in use. Existing service left unchanged.".into();
            state.error = Some(state.status.clone());
        }
        state
            .preferences
            .prices
            .insert(LADDER[1].model.into(), FREE);
        Self {
            root: PathBuf::new(),
            daily_limit: None,
            fund_sats: None,
            qr: None,
            limit_shown: None,
            ports: None,
            app: state.preferences.clone(),
            state,
            auto: Some(LADDER[1].model),
            error: Some("Read-only preview · no live Mesh connection".into()),
            sent: None,
            picked: None,
            preview: true,
            opened: None,
            open: match std::env::var("MESH_PANEL_PREVIEW_OPEN").as_deref() {
                Ok("rules") => Some(Section::Rules),
                Ok("agent") => Some(Section::Agent),
                Ok("payments") => Some(Section::Payments),
                Ok("advanced") => Some(Section::Advanced),
                _ => None,
            },
            copied: None,
            follow: 3,
        }
    }

    fn load(root: PathBuf) -> Self {
        let state = panel_ipc::read_state(&root).unwrap_or_default();
        let auto = state
            .automatic_model
            .as_deref()
            .and_then(|m| LADDER.iter().find(|r| r.model == m).map(|r| r.model));
        Self {
            app: state.preferences.clone(),
            state,
            daily_limit: None,
            fund_sats: None,
            qr: None,
            limit_shown: None,
            ports: None,
            preview: false,
            auto,
            error: None,
            sent: None,
            picked: None,
            open: None,
            opened: None,
            copied: None,
            follow: 3,
            root,
        }
    }

    /// Mesh waits for the answer to a question, which is in front again. What
    /// was clicked is not kept: it would run later, once that is answered.
    fn answer_first(&self) -> bool {
        #[cfg(windows)]
        {
            !self.preview && panel_ipc::question_in_front(self.state.tray_pid)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn pick(&mut self, private: bool, cx: &mut Context<Self>) {
        if self.preview {
            self.act("preview", cx);
            return;
        }
        if self.answer_first() {
            return;
        }
        let saved = !self.state.public;
        if private != saved && self.picked.is_none() {
            self.picked = Some((private, self.state.command_revision));
            self.act(if private { "private" } else { "public" }, cx);
        }
    }

    fn act(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.answer_first() {
            return;
        }
        #[cfg(windows)]
        panel_ipc::let_in_front(self.state.tray_pid);
        if self.preview {
            self.error = Some(PREVIEW.into());
        } else {
            let sent = panel_ipc::send(&self.root, id);
            if sent.is_ok() {
                self.show(id);
            }
            self.after_sending(sent.map_err(|e| format!("Could not reach Mesh: {e}")), cx);
        }
        cx.notify();
    }

    /// Move the control that was clicked: a second click acts on what it shows.
    fn show(&mut self, id: &str) {
        if let Some(rules) = self.state.rules.after(id) {
            self.state.rules = rules;
        } else if id == "login" {
            self.state.at_login = self.state.at_login.map(|on| !on);
        }
    }

    /// Follow what Mesh makes of a command, sooner than the next look at it.
    fn after_sending(&mut self, sent: Result<(), String>, cx: &mut Context<Self>) {
        self.error = sent.err();
        if self.error.is_some() {
            return;
        }
        let followed = self.sent.is_some();
        self.expect_one_more();
        if followed {
            return;
        }
        let root = self.root.clone();
        cx.spawn(async move |panel, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let r = root.clone();
            let next = cx
                .background_executor()
                .spawn(async move { Panel::load(r) })
                .await;
            let waiting = panel.update(cx, |p, cx| {
                p.refresh(next, cx);
                p.sent.is_some()
            });
            if !matches!(waiting, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    fn expect_one_more(&mut self) {
        let taken = self
            .sent
            .map_or(self.state.command_revision, |(until, _)| until);
        self.sent = Some((taken.wrapping_add(1), std::time::Instant::now()));
    }

    /// Whether `next` was written before Mesh took the last command. One that
    /// opens a question is only counted once that is answered.
    fn older(&self, next: &State) -> bool {
        self.sent.is_some_and(|(until, at)| {
            let left = until.wrapping_sub(next.command_revision);
            (1..=u64::MAX / 2).contains(&left) && at.elapsed() < Duration::from_secs(3)
        })
    }

    fn refresh(&mut self, next: Self, cx: &mut Context<Self>) {
        if self.older(&next.state) {
            return;
        }
        self.sent = None;
        let changed = self.state != next.state || self.app != next.app;
        if next.state.sharing && !self.state.sharing {
            self.opened = None;
        }
        let invoice = next.state.funding.invoice.is_some();
        if invoice && self.state.funding.invoice.is_none() {
            // It takes the place of a longer section: show it from its top.
            self.follow = 3;
        }
        self.state = next.state;
        self.app = next.app;
        self.auto = next.auto;
        self.error = still_true(self.error.take(), self.state.busy);
        // The time it can still be paid goes down.
        if changed || self.copied.is_some() || invoice {
            cx.notify();
        }
    }

    /// Why a setting cannot be saved now, if it cannot.
    fn blocked(&self) -> Option<&'static str> {
        if self.preview {
            Some(PREVIEW)
        } else {
            self.state.busy.then_some(BUSY)
        }
    }

    fn edit(&mut self, f: impl FnOnce(&mut AppConfig), cx: &mut Context<Self>) {
        if self.answer_first() {
            return;
        }
        if let Some(why) = self.blocked() {
            self.error = Some(why.into());
            cx.notify();
            return;
        }
        let mut next = self.app.clone();
        f(&mut next);
        let action = if next.model != self.app.model {
            Some(panel_ipc::Action::SetModel(next.model.clone()))
        } else {
            next.prices
                .iter()
                .find(|(m, p)| self.app.prices.get(*m) != Some(*p))
                .map(|(m, p)| panel_ipc::Action::SetPrice {
                    model: m.clone(),
                    price: *p,
                })
        };
        if let Some(action) = action {
            let sent = panel_ipc::send_action(&self.root, &action);
            if sent.is_ok() {
                self.app = next;
            }
            self.after_sending(sent, cx);
        }
        cx.notify();
    }

    fn copy(&mut self, what: &'static str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some((what, std::time::Instant::now()));
        cx.notify();
    }

    /// The model being configured: the explicit choice, else the auto pick.
    fn model(&self) -> Option<&'static str> {
        self.app
            .model
            .as_deref()
            .and_then(|m| LADDER.iter().find(|r| r.model == m).map(|r| r.model))
            .or(self.auto)
    }
}

const PREVIEW: &str = "Preview only. No Mesh settings are changed.";
const BUSY: &str = panel_ipc::BUSY;

/// What is left of the panel's own error: being busy is over once Mesh is not.
fn still_true(error: Option<String>, busy: bool) -> Option<String> {
    error.filter(|e| busy || e != BUSY)
}

/// What to show in red: the engine's error first, then what became of the last
/// click, which never hides it. The headline already gives the engine's when
/// nothing runs, unless it says that Mesh is starting or applying a change.
fn errors(state: &State, own: Option<&String>) -> Vec<String> {
    let in_headline = state.stopped && !state.starting && !state.busy;
    let engine = state.error.iter().filter(|_| !in_headline);
    // Mesh keeps it until the next action; being busy ends sooner.
    let action = state.action_error.iter();
    engine
        .chain(action.filter(|e| state.busy || *e != BUSY))
        .chain(own)
        .cloned()
        .collect()
}

fn requests(n: u64) -> String {
    format!("{} request{}", sats(n), if n == 1 { "" } else { "s" })
}

/// What this computer is doing for the mesh now: a word and a line.
fn headline(state: &State) -> (&'static str, String) {
    if state.quitting {
        return ("Closing…", "Mesh stops sharing first".into());
    }
    if state.starting {
        // A first start can be fetching files: the status says how far it is.
        let line = match state.status.as_str() {
            "" | mesh_tray::status::STARTING => {
                format!("Getting {} ready", mesh_tray::THIS_COMPUTER)
            }
            status => status.into(),
        };
        return ("Starting…", line);
    }
    if state.busy {
        return ("Applying…", "Mesh restarts with your change".into());
    }
    if state.stopped {
        return ("Not running", state.error.clone().unwrap_or_default());
    }
    let refused = state.activity.and_then(|a| a.refused).map(|r| r.text());
    let alone = mesh_tray::status::alone(state.activity);
    if !state.sharing {
        let line = if let Some(refused) = refused {
            refused
        } else if alone {
            mesh_tray::status::ALONE
        } else {
            "Mesh uses models on other computers"
        };
        return ("Not sharing", line.into());
    }
    if let Some(why) = state.share_status.strip_prefix("Paused: ") {
        return ("Paused", why.into());
    }
    if let Some(why) = &state.waiting {
        return ("Not sharing yet", why.clone());
    }
    if nothing_fits(state) {
        let mut line = format!("No model fits {}", mesh_tray::THIS_COMPUTER);
        if !alone {
            line += ". Mesh uses models on other computers";
        }
        return ("Not sharing", line);
    }
    match (state.activity, &state.serving) {
        (Some(a), _) if a.active > 0 => {
            let speed = a
                .tps_tenths
                .map(|t| format!(" · {}.{} tok/s", t / 10, t % 10))
                .unwrap_or_default();
            (
                "Working",
                format!("Answering {}{speed}", requests(a.active)),
            )
        }
        (_, None) => ("Not sharing yet", "No model loaded yet".into()),
        (Some(a), _) if refused.is_none() && a.completed > 0 => (
            "Sharing",
            format!("{} answered since launch", requests(a.completed)),
        ),
        _ => ("Sharing", refused.unwrap_or("Ready for requests").into()),
    }
}

/// The models offered are those this machine has room for, whatever is free
/// right now.
fn nothing_fits(state: &State) -> bool {
    state.serving.is_none() && state.available_models.is_empty()
}

/// There is nothing to stop on a machine too small for any model.
fn shows_switch(state: &State) -> bool {
    !state.sharing || state.starting || state.waiting.is_some() || !nothing_fits(state)
}

/// Automatic is always first. Keep the current explicit choice visible even
/// when it is no longer eligible, so the selector never misrepresents settings.
fn model_choices(state: &State) -> Vec<(Option<String>, String)> {
    let mut choices = vec![(None, "Automatic (default)".into())];
    for rung in LADDER {
        if state.available_models.iter().any(|m| m == rung.model)
            || state.preferences.model.as_deref() == Some(rung.model)
        {
            choices.push((Some(rung.model.into()), rung.label.into()));
        }
    }
    if let Some(model) = &state.preferences.model {
        if !choices.iter().any(|(m, _)| m.as_ref() == Some(model)) {
            choices.push((Some(model.clone()), model.clone()));
        }
    }
    choices
}

/// The body of an unfolded section.
fn card(palette: Palette, id: &'static str, title: &'static str) -> Card {
    Card {
        id,
        lines: 0,
        body: div().flex().flex_col().gap_2().px_5().pb_4(),
    }
    .when(!title.is_empty(), |c| c.child(muted(palette, title)))
}

/// A column of lines, each of which the keyboard brings into view.
struct Card {
    id: &'static str,
    lines: usize,
    body: Div,
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        for element in elements {
            let line = Line::new((self.id, self.lines), element);
            self.lines += 1;
            self.body.extend([line.into_any_element()]);
        }
    }
}

impl Styled for Card {
    fn style(&mut self) -> &mut StyleRefinement {
        self.body.style()
    }
}

impl IntoElement for Card {
    type Element = Div;

    fn into_element(self) -> Div {
        self.body
    }
}

/// What the window keeps: the panel's own state is loaded on another thread.
#[derive(Default)]
struct View {
    scroll: ScrollHandle,
    /// The last control that had the focus.
    focused: Option<FocusHandle>,
}

impl Global for View {}

/// One line of the panel, which scrolls into view when the keyboard reaches it.
#[derive(IntoElement)]
struct Line {
    id: ElementId,
    content: AnyElement,
}

impl Line {
    fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
        }
    }
}

impl RenderOnce for Line {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window.use_keyed_state(self.id, cx, |_, cx| cx.focus_handle());
        let handle = handle.read(cx).clone();
        div()
            .track_focus(&handle)
            // Before the content: after it, it would measure from its end.
            .on_prepaint(move |line, window, cx| {
                if !handle.contains_focused(window, cx) {
                    return;
                }
                let focused = window.focused(cx);
                let view = cx.default_global::<View>();
                if view.focused == focused {
                    return;
                }
                view.focused = focused;
                let scroll = view.scroll.clone();
                // Not after a click: what is clicked is in view, and would move
                // away from the mouse.
                if window.last_input_was_keyboard() {
                    // With some room for the ring around the control.
                    scroll_to(&scroll, line.dilate(px(8.)));
                    window.request_animation_frame();
                }
            })
            .child(self.content)
    }
}

fn chip(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool) -> Button {
    Button::new(id)
        .label(text)
        .selected(on)
        .when(on, |b| b.primary())
        .when(!on, |b| b.ghost())
}

/// A one-off action; outlined, so it reads as a button and not as text.
fn action(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Button {
    Button::new(id).label(text).outline().small()
}

fn switch(id: &'static str, label: impl Into<SharedString>, on: bool) -> Switch {
    Switch::new(id).label(label.into()).checked(on)
}

/// A bundled alpha mask, painted in one colour.
fn mask(alpha: &[u8], width: u32, color: u32) -> std::sync::Arc<RenderImage> {
    let [_, r, g, b] = color.to_be_bytes();
    let bgra = alpha.iter().flat_map(|a| [b, g, r, *a]).collect();
    let height = alpha.len() as u32 / width;
    let buffer = image::RgbaImage::from_raw(width, height, bgra).expect("bundled artwork");
    std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

type QrImage = std::sync::Arc<RenderImage>;

/// How long a copy is confirmed.
const COPIED: Duration = Duration::from_secs(4);

const ARMS: usize = 5;

/// The middle of each arm in the 256-pixel mark, clockwise from the top. The
/// border halfway between two of them runs through the gap between the arms.
const ARM_CENTRES: [(i32, i32); ARMS] = [(126, 42), (199, 98), (174, 188), (83, 187), (54, 99)];

/// Which arm of the 256-pixel mark a pixel belongs to: the nearest.
fn arm_at(index: usize) -> usize {
    let (x, y) = ((index % 256) as i32, (index / 256) as i32);
    (0..ARMS)
        .min_by_key(|arm| {
            let (cx, cy) = ARM_CENTRES[*arm];
            (x - cx).pow(2) + (y - cy).pow(2)
        })
        .unwrap_or(0)
}

/// How things move when they change: a quarter of a second, quick to start and
/// soft to land. It reverses from where it is, and is skipped altogether when
/// the system asks for reduced motion.
fn smooth() -> Transition {
    Transition::new(Duration::from_millis(250))
        .easing(Easing::cubic_bezier(0.55, 0.55, 0., 1.).unwrap_or_default())
}

/// The opening, in seconds: a moment for the window itself to appear, then one
/// arm after the other, each slow enough to be followed by eye.
const OPENING_DELAY: f32 = 0.15;
const ARM_EVERY: f32 = 0.14;
const ARM_TRAVEL: f32 = 0.9;
/// When every arm has arrived.
const OPENING: f32 = OPENING_DELAY + ARM_EVERY * (ARMS - 1) as f32 + ARM_TRAVEL;

/// How far along its way in an arm is (0 to 1), `t` seconds into the opening.
fn arrival(t: f32, arm: usize) -> f32 {
    let x = (t - OPENING_DELAY - arm as f32 * ARM_EVERY) / ARM_TRAVEL;
    1. - (1. - x.clamp(0., 1.)).powi(4)
}

struct Artwork {
    /// The five arms of the mark, clockwise from the top.
    arms: [std::sync::Arc<RenderImage>; ARMS],
    wordmark: std::sync::Arc<RenderImage>,
}

fn artwork(dark: bool) -> &'static Artwork {
    static ART: [std::sync::OnceLock<Artwork>; 2] =
        [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
    ART[usize::from(dark)].get_or_init(|| {
        let ink = Palette::new(dark).text;
        Artwork {
            arms: std::array::from_fn(|arm| {
                let mark = include_bytes!("../../assets/mesh-mark.a8");
                let alpha: Vec<u8> = (mark.iter().enumerate())
                    .map(|(i, a)| if arm_at(i) == arm { *a } else { 0 })
                    .collect();
                mask(&alpha, 256, ink)
            }),
            wordmark: mask(include_bytes!("../../assets/mesh-wordmark.a8"), 232, ink),
        }
    })
}

/// Seconds since the panel started, for the mark's pulse.
fn clock() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32()
}

/// Read once: a change in Windows shows the next time the panel opens.
fn text_scale() -> f32 {
    static SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SCALE.get_or_init(mesh_tray::text_size::factor)
}

fn accent_theme(cx: &mut App) {
    use gpui_kit::component::Theme;
    Theme::update(cx, |theme| {
        let p = Palette::new(theme.is_dark());
        let (ink, paper) = (rgb(p.text), rgb(p.bg));
        theme.font_size = px(16. * text_scale());
        theme.mono_font_size = px(13. * text_scale());
        theme.background = paper.into();
        theme.foreground = ink.into();
        theme.muted_foreground = rgb(p.muted).into();
        theme.border = rgb(p.line).into();
        theme.input = rgb(p.control).into();
        theme.ring = rgb(p.muted).into();
        theme.primary = ink.into();
        theme.primary_hover = ink.into();
        theme.primary_active = ink.into();
        theme.primary_foreground = paper.into();
        theme.button_primary = ink.into();
        theme.button_primary_hover = ink.into();
        theme.button_primary_active = ink.into();
        theme.button_primary_foreground = paper.into();
        theme.popover = rgb(p.hover).into();
        theme.popover_foreground = ink.into();
        // `switch` is the track when off: it must not look like the on colour.
        theme.switch = rgb(p.control).into();
        theme.switch_thumb = paper.into();
    });
}

fn muted(palette: Palette, text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(rgb(palette.muted))
        .child(text.into())
}

/// " (≈ $1.23)" when a BTC/USD rate is known, else nothing.
fn usd(n: u64, st: &State) -> String {
    st.usd_per_btc_cents
        .map(|c| format!(" (≈ {})", mesh_tray::fx::usd(n, c as f64 / 100.0)))
        .unwrap_or_default()
}

/// Move a minute-of-day by `delta` hours, wrapping at midnight.
/// A price is only asked where there is a wallet to receive it.
fn price_now(price: bool, wallet: bool) -> &'static str {
    match (price, wallet) {
        (true, true) => "Charging",
        (true, false) => "Free, no wallet yet",
        (false, _) => "Free",
    }
}

/// An hour later or earlier, and past `other`: a window that ends when it
/// starts is none, and stopping there would look like a dead button.
fn shift(minute: u16, delta: i32, other: u16) -> u16 {
    let step = |from: u16| (i32::from(from) + delta * 60).rem_euclid(1440) as u16;
    let next = step(minute);
    if next == other {
        step(next)
    } else {
        next
    }
}

/// What a screen reader says for one step of the sharing window.
fn step_name(which: &str, now: &str, delta: i32) -> String {
    let end = if which == "start" { "From" } else { "To" };
    let way = if delta < 0 { "earlier" } else { "later" };
    format!("{end} {now}, one hour {way}")
}

/// "From − 10:00 +   To − 15:00 +": steps the sharing window an hour at a time.
fn hours_editor(
    palette: Palette,
    h: mesh_tray::share_rules::Hours,
    cx: &mut Context<Panel>,
) -> Div {
    let fmt = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
    let stepper = |which: &'static str, value: u16, cx: &mut Context<Panel>| {
        let step = move |delta: i32| {
            move |p: &mut Panel, _: &ClickEvent, _: &mut Window, cx: &mut Context<Panel>| {
                let (start, end) = if which == "start" {
                    (shift(h.start, delta, h.end), h.end)
                } else {
                    (h.start, shift(h.end, delta, h.start))
                };
                p.act(&format!("share:hours={}-{}", fmt(start), fmt(end)), cx);
            }
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(muted(palette, if which == "start" { "From" } else { "To" }))
            .child(
                action((which, 0usize), "−")
                    .accessibility_label(step_name(which, &fmt(value), -1))
                    .on_click(cx.listener(step(-1))),
            )
            .child(
                div()
                    .w(rems(2.75))
                    .flex()
                    .justify_center()
                    .child(fmt(value)),
            )
            .child(
                action((which, 1usize), "+")
                    .accessibility_label(step_name(which, &fmt(value), 1))
                    .on_click(cx.listener(step(1))),
            )
    };
    div()
        .flex()
        .gap_4()
        .child(stepper("start", h.start, cx))
        .child(stepper("end", h.end, cx))
}

/// What a screen reader says for a section's header.
fn fold_name(title: &str, now: &str, open: bool) -> String {
    let state = if open { "expanded" } else { "collapsed" };
    [title, now, state]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A folded section's header: title, what it is set to, and a chevron.
fn fold(
    palette: Palette,
    id: &'static str,
    title: &'static str,
    open: bool,
    now: String,
) -> Button {
    Button::new(id)
        .ghost()
        .w_full()
        .h(ROW)
        .px_0()
        .rounded_none()
        .accessibility_label(fold_name(title, &now, open))
        .child(
            row(title).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(rgb(palette.muted))
                    .child(now)
                    .child(if open { "▴" } else { "▾" }),
            ),
        )
}

const ROW: Rems = rems(2.875);

/// One line of the list: a title, then its control on the right.
fn row(title: &'static str) -> Div {
    div()
        .flex()
        .w_full()
        .h(ROW)
        .px_5()
        .items_center()
        .justify_between()
        .gap_3()
        .child(title)
}

fn sats(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = match std::env::var("MESH_PANEL_PREVIEW_THEME")
            .ok()
            .as_deref()
            .filter(|_| self.preview)
        {
            Some("light") => false,
            Some("dark") => true,
            _ => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        let palette = Palette::new(dark);
        let st = self.state.clone();
        let saved_private = !self.state.public;
        // Show the pick at once; drop it once saved, or after the confirm
        // dialog has had time to be answered (cancel reverts).
        if let Some((_, revision)) = self.picked {
            if st.command_revision != revision {
                self.picked = None;
            }
        }
        let switching = self.picked.is_some();
        let private = self.picked.map_or(saved_private, |(p, _)| p);
        let rules = st.rules.clone();
        let model = self.model();

        let art = artwork(dark);
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_5()
            .pt(px(if cfg!(target_os = "macos") { 40. } else { 18. }))
            .pb(px(10.))
            .child(
                img(art.wordmark.clone())
                    .flex_none()
                    .h(px(18.))
                    .w(px(18. * 232. / 48.)),
            )
            .child(
                // The headline gives the reason in full.
                muted(
                    palette,
                    if st.stopped || st.starting {
                        String::new()
                    } else {
                        st.status.clone()
                    },
                )
                .min_w_0()
                .flex_1()
                .text_right()
                .truncate(),
            );

        let mut network = div().flex().flex_col().child(
            row("Network").child(
                ButtonGroup::new("network-mode")
                    .bg(rgb(palette.line))
                    .rounded_md()
                    .compact()
                    .small()
                    .disabled(st.busy || switching)
                    .child(chip("public", "Public", !private))
                    .child(chip("private", "Private", private))
                    .on_click(cx.listener(|p, selected: &Vec<usize>, _, cx| {
                        if let Some(index) = selected.first() {
                            p.pick(*index == 1, cx);
                        }
                    })),
            ),
        );
        if private && !switching {
            network = network.child(
                div()
                    .flex()
                    .gap_2()
                    .px_5()
                    .pb_4()
                    .child(
                        action("invite", "Invite someone…")
                            .on_click(cx.listener(|p, _, _, cx| p.act("invite", cx))),
                    )
                    .child(
                        action("join", "Join with an invite…")
                            .on_click(cx.listener(|p, _, _, cx| p.act("join", cx))),
                    ),
            );
        }

        let rules_card = card(palette, "rules", "")
            .child(
                switch("hours", "Only at certain hours", rules.hours_on)
                    .on_click(cx.listener(|p, _, _, cx| p.act("share:hours", cx))),
            )
            .when(rules.hours_on, |d| {
                d.child(hours_editor(palette, rules.hours, cx))
            })
            .when(mesh_tray::presence::SUPPORTED, |d| {
                d.child(
                    switch("away", "Only when you are away", rules.only_away)
                        .on_click(cx.listener(|p, _, _, cx| p.act("share:away", cx))),
                )
            })
            .when(rules.only_away, |d| {
                d.child(muted(
                    palette,
                    format!(
                        "After {} minutes without the keyboard or mouse.",
                        mesh_tray::presence::AWAY_AFTER.as_secs() / 60
                    ),
                ))
            })
            .when(mesh_tray::gaming::SUPPORTED, |d| {
                d.child(
                    switch("games", "Pause while a game runs", rules.yield_games)
                        .on_click(cx.listener(|p, _, _, cx| p.act("share:games", cx))),
                )
            })
            .when(mesh_tray::presence::has_battery(), |d| {
                d.child(
                    switch("battery", "Pause on battery", rules.yield_battery)
                        .on_click(cx.listener(|p, _, _, cx| p.act("share:battery", cx))),
                )
            })
            .when(mesh_tray::pressure::SUPPORTED, |d| {
                d.child(
                    switch(
                        "yield",
                        if cfg!(windows) {
                            format!("Pause when {} is low on memory", mesh_tray::THIS_COMPUTER)
                        } else {
                            format!("Pause when {} is busy", mesh_tray::THIS_COMPUTER)
                        },
                        rules.yield_busy,
                    )
                    .on_click(cx.listener(|p, _, _, cx| p.act("share:yield", cx))),
                )
            })
            .when(mesh_tray::awake::SUPPORTED, |d| {
                d.child(
                    switch(
                        "awake",
                        format!("Keep {} on while it shares", mesh_tray::THIS_COMPUTER),
                        rules.stay_awake,
                    )
                    .on_click(cx.listener(|p, _, _, cx| p.act("share:awake", cx))),
                )
            })
            .when(rules.stay_awake, |d| {
                d.child(muted(
                    palette,
                    if mesh_tray::presence::has_battery() {
                        "The screen still turns off. On battery, it can sleep."
                    } else {
                        "The screen still turns off."
                    },
                ))
            })
            .when_some(st.at_login, |d, on| {
                d.child(
                    switch("login", "Start Mesh when you sign in", on)
                        .on_click(cx.listener(|p, _, _, cx| p.act("login", cx))),
                )
            });

        let choices = model_choices(&st);
        let selected = self.app.model.clone();
        let label = selected
            .as_deref()
            .map(app_config::label)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "Automatic{}",
                    self.auto
                        .map(|m| format!(" · {}", app_config::label(m)))
                        .unwrap_or_default()
                )
            });
        let panel = cx.entity().downgrade();
        let picker = Button::new("model-picker")
            .ghost()
            .small()
            .label(format!("{label} ▾"))
            .accessibility_label(format!("Model, {label}"))
            .disabled(st.busy)
            .dropdown_menu(move |mut menu, _, _| {
                for (value, label) in &choices {
                    let panel = panel.clone();
                    let value = value.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == selected)
                            .on_click(move |_, _, cx| {
                                let _ = panel
                                    .update(cx, |p, cx| p.edit(|a| a.model = value.clone(), cx));
                            }),
                    );
                }
                menu
            });
        let (title, line) = headline(&st);
        let warning = if self.preview {
            palette.muted
        } else if dark {
            0xff8585
        } else {
            0xb42318
        };
        // The mark is the state: lit while sharing, dim when not, and a slow
        // pulse only while requests are running or Mesh is restarting.
        let pulses = matches!(title, "Working" | "Starting…" | "Applying…") && !cx.reduce_motion();
        let lit = pulses || title == "Sharing" || title == "Working";
        let lit = transition("lit", if lit { 1. } else { 0.22 }, smooth(), window, cx);
        let pulse = transition("pulse", f32::from(pulses), smooth(), window, cx);
        if pulse > 0. {
            window.request_animation_frame();
        }
        let glow = lit * (1. - pulse * 0.3 * (1. - (clock() * 2.6).cos()));
        let big = |b: Button| b.large().flex_1().h(rems(2.625)).rounded(px(10.));
        let toggle = |id, text, primary: bool| {
            big(Button::new(id).label(text))
                .map(|b| if primary { b.primary() } else { b.outline() })
        };
        // An open section needs the room more than the mark does: 0 is roomy,
        // 1 is compact, and the panel glides between the two.
        let compact = f32::from(self.open.is_some());
        let compact = transition("compact", compact, smooth(), window, cx);
        let between = |roomy: f32, tight: f32| px(roomy + (tight - roomy) * compact);
        let mark = between(104., 48.);
        // The arms come together when the panel opens or sharing starts: the
        // computers of a mesh joining up.
        let opened = self.opened.get_or_insert_with(std::time::Instant::now);
        let opening = if cx.reduce_motion() {
            OPENING
        } else {
            opened.elapsed().as_secs_f32()
        };
        if opening < OPENING {
            window.request_animation_frame();
        }
        let hero = div()
            .flex()
            .flex_col()
            .items_center()
            .px_5()
            .pt(between(20., 4.))
            .pb(between(26., 18.))
            .child(
                div()
                    .relative()
                    .size(mark)
                    .children(art.arms.iter().enumerate().map(|(i, arm)| {
                        let there = arrival(opening, i);
                        let away = mark * ((1. - there) * 0.27);
                        let angle = std::f32::consts::TAU * i as f32 / ARMS as f32;
                        img(arm.clone())
                            .absolute()
                            .left(away * angle.sin())
                            .top(away * -angle.cos())
                            .size(mark)
                            .opacity(glow * there)
                    })),
            )
            .child(
                div()
                    .pt(between(18., 8.))
                    .text_size(rems(1.375))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .w_full()
                    .pt(px(2.))
                    .text_center()
                    .text_color(rgb(palette.muted))
                    .child(line),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .gap_2()
                    .pt(between(22., 14.))
                    // The filled button is the likely next step.
                    .child(
                        toggle("chat", "Open chat", st.sharing)
                            .on_click(cx.listener(|p, _, _, cx| p.act("chat", cx))),
                    )
                    .children(shows_switch(&st).then(|| {
                        toggle(
                            "compute",
                            if st.sharing {
                                "Stop sharing"
                            } else if cfg!(target_os = "macos") {
                                "Share this Mac"
                            } else if cfg!(windows) {
                                "Share this PC"
                            } else {
                                "Share this computer"
                            },
                            !st.sharing,
                        )
                        // Mesh takes this one while it starts, not the others.
                        .disabled(st.busy && !(st.starting && st.sharing))
                        .on_click(cx.listener(|p, _, _, cx| p.act("compute", cx)))
                    })),
            );
        let model_row = st
            .sharing
            .then(|| row("Model").child(div().mr(px(-8.)).child(picker)));

        let earn = model.filter(|_| !private).map(|m| {
            let price = self.app.price_for(m);
            let suggested = LADDER.iter().find(|r| r.model == m).map(|r| r.suggested);
            let base = price.or(suggested);
            let set = move |p: &mut Panel, v: Price, cx: &mut Context<Panel>| {
                p.edit(
                    |a| {
                        a.prices.insert(m.to_string(), v);
                    },
                    cx,
                )
            };
            let mut c = card(palette, "earn", "Earn for compute shared").child(
                switch(
                    "earn",
                    format!("Charge for {}", app_config::label(m)),
                    price.is_some(),
                )
                .on_click(cx.listener(move |p, _, _, cx| {
                    let next = if p.app.price_for(m).is_some() {
                        FREE
                    } else {
                        suggested.unwrap_or(Price {
                            input_sats: 100,
                            output_sats: 100,
                        })
                    };
                    set(p, next, cx)
                })),
            );
            c = match price {
                None => c,
                Some(pr) => c
                    .child(div().child(format!(
                        "{} sats in{} · {} sats out{}, per 1M tokens",
                        sats(pr.input_sats),
                        usd(pr.input_sats, &st),
                        sats(pr.output_sats),
                        usd(pr.output_sats, &st)
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .children([("half", "Lower", 0.5f64), ("double", "Higher", 2.0)].map(
                                |(id, text, f)| {
                                    action(id, text).on_click(cx.listener(move |p, _, _, cx| {
                                        let Some(b) = base else { return };
                                        let s = |v: u64| ((v as f64 * f).round() as u64).max(1);
                                        set(
                                            p,
                                            Price {
                                                input_sats: s(b.input_sats),
                                                output_sats: s(b.output_sats),
                                            },
                                            cx,
                                        )
                                    }))
                                },
                            ))
                            .when_some(suggested.filter(|s| Some(*s) != price), |d, sug| {
                                d.child(
                                    action("suggested", "Suggested")
                                        .on_click(cx.listener(move |p, _, _, cx| set(p, sug, cx))),
                                )
                            }),
                    )
                    .when(!st.wallet, |d| {
                        d.child(muted(
                            palette,
                            "Free for everyone until this computer has a wallet.",
                        ))
                    }),
            };
            c
        });

        let open = self.open;
        let shown = [
            (Section::Rules, "rules-open"),
            (Section::Agent, "agent-open"),
            (Section::Payments, "payments-open"),
            (Section::Advanced, "advanced-open"),
        ]
        .map(|(s, id)| {
            let target = f32::from(open == Some(s));
            transition(id, target, smooth(), window, cx)
        });
        // Kept until the section has finished folding.
        let invoice = st.funding.invoice.clone();
        let earn = earn.filter(|_| invoice.is_none());
        let pay = (!private && shown[Section::Payments as usize] > 0.).then(|| match &invoice {
            Some(invoice) => self.invoice_card(invoice, palette, window, cx),
            None => self.spending_card(palette, window, cx),
        });

        let api_port = st.api_port;
        let model_id = st.model_id.clone();
        let copied = self
            .copied
            .filter(|(what, at)| *what != "invoice" && at.elapsed() < COPIED)
            .map(|(w, _)| w);
        let agent_card = card(palette, "agent", "")
            .child(div().child(format!(
                "OpenAI-compatible API: {}",
                mesh_tray::agent_setup::endpoint(api_port)
            )))
            .child(muted(palette, match &st.serving {
                Some(m) => format!("Model on this machine: {m}. No API key needed."),
                None => "Models from the Mesh are listed at /v1/models. No API key needed.".into(),
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(st.goose_available, |d| d.child(
                        chip("launch-goose", "Open Goose…", true)
                            .on_click(cx.listener(|p, _, _, cx| p.act("goose", cx))),
                    ))
                    .when(st.pi_available, |d| d.child(
                        chip("launch-pi", "Open Pi…", true)
                            .on_click(cx.listener(|p, _, _, cx| p.act("pi", cx))),
                    ))
                    .child(action("copy-prompt", "Copy setup prompt").on_click(cx.listener({
                        let model_id = model_id.clone();
                        move |p, _, _, cx| {
                            let text = mesh_tray::agent_setup::prompt(api_port, model_id.as_deref());
                            p.copy("prompt", text, cx)
                        }
                    })))
                    .child(action("copy-url", "Copy endpoint").on_click(cx.listener(
                        move |p, _, _, cx| {
                            p.copy("endpoint", mesh_tray::agent_setup::endpoint(api_port), cx)
                        },
                    ))),
            )
            .child(muted(palette, match copied {
                Some(w) => format!("Copied {w}."),
                None => "Paste the prompt into goose, pi or any agent: it sets itself up, keeps your existing providers, and checks with one request.".into(),
            }));

        let advanced_card = (shown[Section::Advanced as usize] > 0.)
            .then(|| self.advanced_card(palette, window, cx));

        let rules_now = if rules.hours_on {
            rules.hours.label()
        } else if rules.only_away {
            "When you are away".into()
        } else {
            "Any time".into()
        };
        let price = model.and_then(|m| self.app.price_for(m));
        let price_now = price_now(price.is_some(), st.wallet);
        let item = || div().border_t_1().border_color(rgb(palette.line));
        // First in the list: a mesh works best when its machines run the same Mesh.
        let update_row = st.update.then(|| {
            row("A new version is out").child(
                action("update", "Download")
                    .on_click(cx.listener(|p, _, _, cx| p.act("update", cx))),
            )
        });
        let mut lines: Vec<Div> = update_row
            .into_iter()
            .chain(model_row)
            .enumerate()
            .map(|(i, r)| item().child(Line::new(("row", i), r)))
            .collect();
        lines.push(item().child(Line::new("network", network)));
        let mut unfolding = None;
        let mut section = |s: Section, id, title, now: String, body: Vec<Card>| {
            let is_open = open == Some(s);
            let shown = shown[s as usize];
            let header =
                fold(palette, id, title, is_open, now).on_click(cx.listener(move |p, _, _, cx| {
                    p.open = (p.open != Some(s)).then_some(s);
                    p.follow = 3;
                    cx.notify();
                }));
            if is_open {
                // The hero comes first in the scrolled column.
                unfolding = Some((lines.len() + 1, shown));
            }
            let header = Line::new(("section", s as usize), header);
            lines.push(item().child(header).when(shown > 0., |d| {
                let body = div().flex().flex_col().opacity(shown).children(body);
                d.child(MotionReveal::new(
                    ("body", s as usize),
                    shown,
                    body.into_any_element(),
                ))
            }));
        };
        section(
            Section::Rules,
            "rules",
            "When to share",
            rules_now,
            vec![rules_card],
        );
        section(
            Section::Agent,
            "agent",
            "Use with your agent",
            String::new(),
            vec![agent_card],
        );
        if !private {
            section(
                Section::Payments,
                "payments",
                "Payments",
                price_now.into(),
                earn.into_iter().chain(pay).collect(),
            );
        }
        section(
            Section::Advanced,
            "advanced",
            "Advanced",
            String::new(),
            advanced_card.into_iter().collect(),
        );

        let scroll = cx.default_global::<View>().scroll.clone();
        if let Some((line, shown)) = unfolding.filter(|_| self.follow > 0) {
            keep_in_view(&scroll, line);
            if shown >= 1. {
                self.follow -= 1;
            }
            window.request_animation_frame();
        }

        // A key goes to what has the focus: with nothing focused, as when the panel
        // opens or when a control goes away, Tab would do nothing.
        let panel = window.use_keyed_state("focus", cx, |_, cx| cx.focus_handle());
        let panel = panel.read(cx).clone();
        if window.focused(cx).is_none() {
            window.focus(&panel, cx);
        }

        // It stays in place: an open section scrolls the rest out of sight, and
        // a click that was refused would seem to do nothing.
        let errors = errors(&st, self.error.as_ref());
        let errors = (!errors.is_empty()).then(|| {
            div()
                .w_full()
                .px_5()
                .py(px(8.))
                .text_sm()
                .text_center()
                .text_color(rgb(warning))
                .border_b_1()
                .border_color(rgb(palette.line))
                .children(errors.into_iter().map(|e| div().w_full().child(e)))
        });

        let content = div()
            .id("panel")
            .track_focus(&panel)
            .track_scroll(&scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .text_sm()
            .child(Line::new("hero", hero))
            .children(lines)
            .into_any_element();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(palette.bg))
            .text_color(rgb(palette.text))
            // The rest passes under it: a line keeps the two apart.
            .child(
                header
                    .border_b_1()
                    .border_color(rgb(if scroll.offset().y < px(0.) {
                        palette.line
                    } else {
                        palette.bg
                    })),
            )
            .children(errors)
            .child(content)
    }
}

/// How tall the panel opens, given what the taskbar leaves of the screen. The
/// title bar and the edge come on top of it, except on macOS, where the panel
/// is drawn under them: a small screen would otherwise lose the title bar.
fn height(room: Option<Pixels>, scale: f32) -> f32 {
    let frame = if cfg!(target_os = "macos") { 0. } else { 40. };
    let wanted = 640. * scale;
    room.map_or(wanted, |room| (f32::from(room) - frame).clamp(240., wanted))
}

/// How wide the panel opens: larger text needs more room, if there is any.
fn width(room: Option<Pixels>, scale: f32) -> f32 {
    let wanted = 420. * scale;
    room.map_or(wanted, |room| f32::from(room).clamp(420., wanted))
}

/// Scroll down just enough to show the whole of `line`, never past its own title.
fn keep_in_view(scroll: &ScrollHandle, line: usize) {
    let Some(mut item) = scroll.bounds_for_item(line) else {
        return;
    };
    item.origin.y += scroll.offset().y;
    if item.bottom() > scroll.bounds().bottom() {
        scroll_to(scroll, item);
    }
}

/// Scroll just enough to show `line`, given where it is in the window.
fn scroll_to(scroll: &ScrollHandle, line: Bounds<Pixels>) {
    let (view, mut offset) = (scroll.bounds(), scroll.offset());
    offset.y -= step(line.top() - view.top(), line.bottom() - view.bottom());
    // Not past either end.
    offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.));
    scroll.set_offset(offset);
}

/// How far to scroll for a line whose top is `above` that of the view, when
/// negative, and whose end is `hidden` below that of the view, when positive.
fn step(above: Pixels, hidden: Pixels) -> Pixels {
    if above < px(0.) {
        above
    } else {
        hidden.min(above).max(px(0.))
    }
}

fn main() {
    #[cfg(all(feature = "visual-test", target_os = "macos"))]
    if let Some(output) =
        std::env::args().find_map(|a| a.strip_prefix("--capture=").map(str::to_owned))
    {
        capture_preview(&output);
        return;
    }

    // A read-only visual preview never reads the user's profile or starts an engine.
    let preview = std::env::args().any(|a| a == "--preview");
    #[cfg(windows)]
    if !preview && start_the_tray() {
        return;
    }
    let root = if preview {
        PathBuf::new()
    } else {
        let Ok(root) = settings::data_root() else {
            return;
        };
        root
    };
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let room = cx.primary_display().map(|d| d.visible_bounds().size);
        let scale = text_scale();
        let size = size(
            px(width(room.map(|room| room.width), scale)),
            px(height(room.map(|room| room.height), scale)),
        );
        let bounds = Bounds::centered(None, size, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Mesh".into()),
                // Windows drops its close button with a transparent title bar.
                appears_transparent: cfg!(target_os = "macos"),
                ..Default::default()
            }),
            kind: WindowKind::Normal,
            focus: true,
            ..Default::default()
        };
        let r = root.clone();
        let (window, view) = gpui_kit::open_window(options, cx, move |w, cx| {
            use gpui_kit::component::{Theme, ThemeMode};
            Theme::sync_system_appearance(Some(w), cx);
            accent_theme(cx);
            if preview {
                match std::env::var("MESH_PANEL_PREVIEW_THEME").ok().as_deref() {
                    Some("light") => Theme::change(ThemeMode::Light, Some(w), cx),
                    Some("dark") => Theme::change(ThemeMode::Dark, Some(w), cx),
                    _ => (),
                }
            }
            accent_theme(cx);
            let fixed = preview && std::env::var_os("MESH_PANEL_PREVIEW_THEME").is_some();
            w.observe_window_appearance(move |w, cx| {
                if !fixed {
                    Theme::sync_system_appearance(Some(w), cx);
                }
                accent_theme(cx);
                cx.refresh_windows();
            })
            .detach();
            cx.new(|_| {
                if preview {
                    Panel::preview()
                } else {
                    Panel::load(r)
                }
            })
        })
        .expect("open panel window");
        cx.activate(true);
        if preview {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            return;
        }
        let view = view.downgrade();
        let mut raised = None;
        cx.spawn(async move |cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let r = root.clone();
            let next = cx
                .background_executor()
                .spawn(async move { Panel::load(r) })
                .await;
            // The tray is gone: the panel has nothing to control.
            if next.state.tray_pid != 0 && !panel_ipc::alive(next.state.tray_pid) {
                cx.update(|cx| cx.quit());
                break;
            }
            // Settings was picked while open: come forward (and unminimize).
            if raised.is_some_and(|r| r != next.state.raise) {
                let _ = window.update(cx, |_, w, cx| {
                    cx.activate(true);
                    w.activate_window();
                });
            }
            raised = Some(next.state.raise);
            if view.update(cx, |p, cx| p.refresh(next, cx)).is_err() {
                break;
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| cx.quit()).detach();
    });
}

/// The zip shows this program first, before the one that runs Mesh. Alone it
/// would be a panel where nothing works, so start Mesh, which opens it.
#[cfg(windows)]
fn start_the_tray() -> bool {
    if std::env::args().any(|a| a == panel_ipc::FROM_TRAY)
        || settings::data_root().is_ok_and(|root| panel_ipc::running_tray(&root).is_some())
    {
        return false;
    }
    std::env::current_exe().is_ok_and(|exe| {
        let mesh = std::process::Command::new(exe.with_file_name("mesh-tray.exe")).spawn();
        mesh.is_ok()
    })
}

/// Uses the real Metal renderer without screen-recording permission or a live engine.
#[cfg(all(feature = "visual-test", target_os = "macos"))]
fn capture_preview(output: &str) {
    use gpui_kit::{
        assets::Assets,
        component::{Theme, ThemeMode},
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        std::sync::Arc::new(Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(gpui_kit::init);
    let dark = std::env::var("MESH_PANEL_PREVIEW_THEME").as_deref() == Ok("dark");
    cx.update(|cx| {
        Theme::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        )
    });
    cx.update(accent_theme);
    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(420.), px(640.)),
                    })),
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| Panel::preview()),
            )
        })
        .unwrap();
    let _ = cx.update_window(handle, |_, w, cx| w.draw(cx)).unwrap();
    cx.capture_screenshot(handle)
        .expect("Metal preview rendering")
        .save(output)
        .unwrap();
    let _ = view;
}

#[cfg(test)]
mod tests {
    use super::{
        arm_at, arrival, errors, fold_name, headline, height, model_choices, price_now, px, shift,
        shows_switch, step_name, still_true, width, Palette, Panel, State, ARMS, BUSY, LADDER,
        OPENING,
    };

    #[test]
    fn the_view_follows_the_keyboard_both_ways() {
        let step = |above, hidden| f32::from(super::step(px(above), px(hidden)));
        assert_eq!(step(30., -80.), 0., "in view");
        assert_eq!(step(400., 25.), 25.);
        assert_eq!(step(-60., -300.), -60.);
        // Taller than the view: its title, not its end.
        assert_eq!(step(40., 200.), 40.);
        assert_eq!(step(-10., 200.), -10.);
    }

    #[test]
    fn the_title_bar_stays_on_a_small_screen() {
        let frame = 640. - height(Some(px(640.)), 1.);
        assert_eq!(height(None, 1.), 640.);
        assert_eq!(height(Some(px(1040.)), 1.), 640., "1080p at 100%");
        // 1366 x 768 at 125%, less the taskbar.
        assert_eq!(height(Some(px(566.)), 1.), 566. - frame);
        // Larger text, up to the size of the screen.
        assert_eq!(height(Some(px(1040.)), 1.5), 960.);
        assert_eq!(height(Some(px(1040.)), 2.25), 1040. - frame);
        assert_eq!(width(Some(px(1920.)), 1.), 420.);
        assert_eq!(width(Some(px(1920.)), 1.5), 630.);
        assert_eq!(width(Some(px(800.)), 2.25), 800.);
    }

    #[test]
    fn quick_clicks_add_up_and_the_last_word_is_the_one_of_mesh() {
        let mut panel = Panel::load("no such folder".into());
        panel.state.command_revision = u64::MAX;
        let before = panel.state.rules.clone();
        for id in [
            "share:hours=11:00-15:00",
            "share:hours=12:00-15:00",
            "share:games",
        ] {
            panel.show(id);
            panel.expect_one_more();
        }
        assert_eq!(panel.state.rules.hours.start, 12 * 60);
        assert_ne!(panel.state.rules.yield_games, before.yield_games);

        // Mesh has taken none, then two of the three.
        let mut mesh = State {
            command_revision: u64::MAX,
            ..Default::default()
        };
        assert!(panel.older(&mesh));
        mesh.command_revision = 1;
        assert!(panel.older(&mesh));
        mesh.command_revision = 2;
        assert!(!panel.older(&mesh));
        // A restarted Mesh counts from zero again: it is not waited for long.
        panel.sent = Some((900, std::time::Instant::now()));
        mesh.command_revision = 0;
        assert!(panel.older(&mesh));
        panel.sent = panel.sent.and_then(|(until, at)| {
            Some((until, at.checked_sub(std::time::Duration::from_secs(4))?))
        });
        assert!(!panel.older(&mesh));
    }

    #[test]
    fn controls_stand_out_from_the_background() {
        fn luminance(color: u32) -> f64 {
            let channel = |shift: u32| {
                let value = f64::from(color >> shift & 0xff) / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        for dark in [true, false] {
            let p = Palette::new(dark);
            let (a, b) = (luminance(p.control), luminance(p.bg));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 3.0, "{ratio:.2} with dark = {dark}");
        }
    }

    #[test]
    fn mark_splits_between_its_arms_and_ends_whole() {
        let mark = include_bytes!("../../assets/mesh-mark.a8");
        for i in (0..mark.len()).filter(|i| i % 256 != 255 && i / 256 != 255) {
            for next in [i + 1, i + 256] {
                // No border may run through ink.
                assert!(arm_at(i) == arm_at(next) || mark[i].min(mark[next]) < 16);
            }
        }
        for arm in 0..ARMS {
            assert_eq!(arrival(0., arm), 0.);
            assert_eq!(arrival(OPENING, arm), 1.);
        }
    }

    #[test]
    fn headline_says_what_is_happening() {
        let mut state = State {
            share_status: "Sharing is off".into(),
            serving: Some("Gemma 4 12B".into()),
            ..Default::default()
        };
        let elsewhere = "Mesh uses models on other computers".into();
        assert_eq!(headline(&state), ("Not sharing", elsewhere));
        state.activity = Some(Default::default());
        assert_eq!(headline(&state).1, mesh_tray::status::ALONE);
        state.activity = None;
        state.sharing = true;
        state.share_status = "Sharing now".into();
        assert_eq!(headline(&state), ("Sharing", "Ready for requests".into()));
        let mut activity = mesh_tray::status::Activity {
            completed: 1_200,
            ..Default::default()
        };
        state.activity = Some(activity);
        assert_eq!(headline(&state).1, "1,200 requests answered since launch");
        activity.completed = 1;
        state.activity = Some(activity);
        assert_eq!(headline(&state).1, "1 request answered since launch");
        let refused = mesh_tray::status::Refused::Clock;
        activity.refused = Some(refused);
        state.activity = Some(activity);
        assert_eq!(headline(&state), ("Sharing", refused.text().into()));
        activity.active = 2;
        activity.tps_tenths = Some(123);
        state.activity = Some(activity);
        assert_eq!(
            headline(&state),
            ("Working", "Answering 2 requests · 12.3 tok/s".into())
        );
        // A pause explains itself, even while a last request finishes.
        state.share_status = "Paused: outside 10:00–15:00".into();
        assert_eq!(headline(&state), ("Paused", "outside 10:00–15:00".into()));
        // The switch says share, but no engine runs to do it.
        state.stopped = true;
        state.error = Some("Port 3232 is already in use.".into());
        assert_eq!(
            headline(&state),
            ("Not running", "Port 3232 is already in use.".into())
        );
        state.busy = true;
        assert_eq!(headline(&state).0, "Applying…");
        let closing = State {
            quitting: true,
            ..state.clone()
        };
        assert_eq!(headline(&closing).0, "Closing…");
        // Nothing was changed: Mesh is only starting, and says how far it is.
        state.starting = true;
        state.status = mesh_tray::status::STARTING.into();
        let ready = format!("Getting {} ready", mesh_tray::THIS_COMPUTER);
        assert_eq!(headline(&state), ("Starting…", ready));
        state.status = "Getting NVIDIA support, 7%".into();
        assert_eq!(headline(&state).1, "Getting NVIDIA support, 7%");
    }

    #[test]
    fn a_machine_is_called_too_small_only_when_no_model_has_room() {
        let mut state = State {
            sharing: true,
            ..Default::default()
        };
        let small = format!("No model fits {}", mesh_tray::THIS_COMPUTER);
        let of_others = format!("{small}. Mesh uses models on other computers");
        assert_eq!(headline(&state), ("Not sharing", of_others));
        state.activity = Some(Default::default());
        assert_eq!(headline(&state), ("Not sharing", small));
        assert!(!shows_switch(&state), "nothing to stop");
        state.sharing = false;
        assert!(shows_switch(&state));
        state.sharing = true;
        // Its engine config can still name a model that fits.
        state.waiting = Some("Loading Qwen3-0.6B…".into());
        assert_eq!(
            headline(&state),
            ("Not sharing yet", "Loading Qwen3-0.6B…".into())
        );
        assert!(shows_switch(&state));
        state.waiting = None;
        state.serving = Some("Qwen3 0.6B".into());
        assert_eq!(headline(&state).0, "Sharing");
        assert!(shows_switch(&state));
        // Short of free memory just now, with nothing picked: not too small.
        state.serving = None;
        state.available_models = vec![LADDER[2].model.into()];
        assert_eq!(
            headline(&state),
            ("Not sharing yet", "No model loaded yet".into())
        );
    }

    #[test]
    fn an_hour_button_never_stops_at_the_other_end() {
        let at = |hour: u16| hour * 60;
        assert_eq!(shift(at(10), 1, at(15)), at(11));
        assert_eq!(shift(at(14), 1, at(15)), at(16));
        assert_eq!(shift(at(11), -1, at(10)), at(9));
        assert_eq!(shift(at(23), 1, at(0)), at(1));
        assert_eq!(shift(at(1), -1, at(0)), at(23));
    }

    #[test]
    fn nothing_is_charged_without_a_wallet() {
        assert_eq!(price_now(true, true), "Charging");
        assert_eq!(price_now(true, false), "Free, no wallet yet");
        assert_eq!(price_now(false, true), "Free");
    }

    #[test]
    fn the_panels_own_error_never_hides_the_engines_and_goes_when_it_is_over() {
        let mut state = State {
            error: Some("Mesh is still stopping…".into()),
            ..Default::default()
        };
        let own = Some(BUSY.to_string());
        assert_eq!(
            errors(&state, own.as_ref()),
            ["Mesh is still stopping…", BUSY]
        );
        // The headline has it, but not why a click was refused.
        state.stopped = true;
        assert_eq!(errors(&state, None), [""; 0]);
        let refused = "Port 4242 is already in use. Nothing changed.";
        state.action_error = Some(refused.into());
        assert_eq!(errors(&state, None), [refused]);
        // Now the headline says "Applying…" instead.
        state.busy = true;
        assert_eq!(errors(&state, None), ["Mesh is still stopping…", refused]);
        assert_eq!(still_true(own.clone(), true), own);
        assert_eq!(still_true(own, false), None);
        let ports = Some("The two ports must be different.".to_string());
        assert_eq!(still_true(ports.clone(), false), ports);
    }

    #[test]
    fn a_screen_reader_gets_the_value_as_well_as_the_name() {
        assert_eq!(
            fold_name("When to share", "Any time", false),
            "When to share, Any time, collapsed"
        );
        assert_eq!(fold_name("Advanced", "", true), "Advanced, expanded");
        assert_eq!(
            step_name("start", "10:00", -1),
            "From 10:00, one hour earlier"
        );
        assert_eq!(step_name("end", "15:00", 1), "To 15:00, one hour later");
    }

    #[test]
    fn model_menu_has_default_first_and_preserves_explicit_choice() {
        let mut state = State {
            available_models: vec![LADDER[1].model.into()],
            ..Default::default()
        };
        let choices = model_choices(&state);
        assert_eq!(choices[0], (None, "Automatic (default)".into()));
        assert_eq!(choices.len(), 2);
        state.preferences.model = Some(LADDER[0].model.into());
        assert_eq!(model_choices(&state).len(), 3);
        state.preferences.model = Some("custom/model".into());
        assert_eq!(
            model_choices(&state).last().unwrap().0.as_deref(),
            Some("custom/model")
        );
    }
}
