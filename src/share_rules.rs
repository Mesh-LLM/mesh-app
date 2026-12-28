//! When to share compute: optional conditions (time of day, a game, the
//! battery, somebody at the computer, a busy machine) that pause the user's
//! "Share compute" choice without changing it. Separate from payments; the only
//! effect is whether the engine serves.
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// A changed answer must hold this many consecutive checks before it flips
/// sharing, so a single odd evaluation (e.g. a clock edge) does not.
pub const STABLE_CHECKS: u32 = 2;
/// After the Mac was last seen under pressure, stay paused this long. Serving
/// can itself add load, so a short calm right after stopping is not enough.
pub const YIELD_COOLDOWN: Duration = Duration::from_secs(10 * 60);
/// A game that went quiet may be loading, or the next one may be starting.
pub const GAME_COOLDOWN: Duration = Duration::from_secs(2 * 60);

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(from = "SavedRules")]
pub struct ShareRules {
    /// Share only between `hours` (local time).
    pub hours_on: bool,
    pub hours: Hours,
    /// Pause while this Mac is under memory or thermal pressure.
    pub yield_busy: bool,
    /// Pause while a game runs. On from the start where games can be seen:
    /// otherwise the first thing sharing does is slow somebody's game down.
    pub yield_games: bool,
    /// Pause on battery power; on from the start for the same reason.
    pub yield_battery: bool,
    /// Share only while nobody is using this computer.
    pub only_away: bool,
    /// Keep this computer from going to sleep while it shares. On from the start
    /// where that is possible: asleep, it shares nothing.
    pub stay_awake: bool,
}

/// Why [`ShareRules::only_away`] pauses.
pub const IN_USE: &str = "Paused: shares when you are away";

impl Default for ShareRules {
    fn default() -> Self {
        Self {
            hours_on: false,
            hours: Hours {
                start: 10 * 60,
                end: 15 * 60,
            },
            yield_busy: false,
            yield_games: crate::gaming::SUPPORTED,
            yield_battery: crate::presence::SUPPORTED,
            only_away: false,
            stay_awake: crate::awake::SUPPORTED,
        }
    }
}

/// The rules as any version saved them.
#[derive(Deserialize)]
#[serde(default)]
struct SavedRules {
    hours_on: bool,
    hours: Hours,
    yield_busy: bool,
    yield_games: bool,
    yield_battery: bool,
    only_away: bool,
    stay_awake: bool,
    /// "Only when sunny", which older versions read from the weather.
    spare_power: bool,
}

impl Default for SavedRules {
    fn default() -> Self {
        let rules = ShareRules::default();
        Self {
            hours_on: rules.hours_on,
            hours: rules.hours,
            yield_busy: rules.yield_busy,
            yield_games: rules.yield_games,
            yield_battery: rules.yield_battery,
            only_away: rules.only_away,
            stay_awake: rules.stay_awake,
            spare_power: false,
        }
    }
}

impl From<SavedRules> for ShareRules {
    /// Someone who shared only when it was sunny shares during the hours, which
    /// are the middle of the day unless they chose others: never all night.
    fn from(saved: SavedRules) -> Self {
        Self {
            hours_on: saved.hours_on || saved.spare_power,
            hours: saved.hours,
            yield_busy: saved.yield_busy,
            yield_games: saved.yield_games,
            yield_battery: saved.yield_battery,
            only_away: saved.only_away,
            stay_awake: saved.stay_awake,
        }
    }
}

impl ShareRules {
    pub fn any(&self) -> bool {
        self.hours_on || self.yield_busy || self.yield_games || self.yield_battery || self.only_away
    }

    /// These rules after a `share:` click, if it is one.
    pub fn after(&self, id: &str) -> Option<Self> {
        let mut next = self.clone();
        match id {
            "share:yield" => next.yield_busy = !next.yield_busy,
            "share:games" => next.yield_games = !next.yield_games,
            "share:battery" => next.yield_battery = !next.yield_battery,
            "share:away" => next.only_away = !next.only_away,
            "share:awake" => next.stay_awake = !next.stay_awake,
            "share:hours" => next.hours_on = !next.hours_on,
            // From the panel's inline controls: set the window directly.
            _ => {
                next.hours = parse_hours(id.strip_prefix("share:hours=")?).ok()?;
                next.hours_on = true;
            }
        }
        Some(next)
    }
}

/// A daily window in minutes since local midnight; `end < start` wraps
/// past midnight (e.g. 22:00–06:00).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct Hours {
    pub start: u16,
    pub end: u16,
}

impl Hours {
    pub fn contains(self, minute: u16) -> bool {
        if self.start <= self.end {
            (self.start..self.end).contains(&minute)
        } else {
            minute >= self.start || minute < self.end
        }
    }

    pub fn label(self) -> String {
        let f = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
        format!("{}–{}", f(self.start), f(self.end))
    }
}

/// "10:00-15:00" (also accepts "10-15" and an en dash).
pub fn parse_hours(text: &str) -> Result<Hours, String> {
    let bad = || "Enter hours like 10:00-15:00".to_string();
    let one = |t: &str| -> Result<u16, String> {
        let t = t.trim();
        let (h, m) = t.split_once(':').unwrap_or((t, "0"));
        let h: u16 = h.trim().parse().map_err(|_| bad())?;
        let m: u16 = m.trim().parse().map_err(|_| bad())?;
        (h < 24 && m < 60).then_some(h * 60 + m).ok_or_else(bad)
    };
    let (a, b) = text
        .split_once('-')
        .or_else(|| text.split_once('–'))
        .ok_or_else(bad)?;
    let hours = Hours {
        start: one(a)?,
        end: one(b)?,
    };
    (hours.start != hours.end).then_some(hours).ok_or_else(bad)
}

/// What the conditions currently say. `None` means unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    /// Local minutes since midnight.
    pub minute: Option<u16>,
    /// Why the Mac is (or recently was) under pressure.
    pub pressure: Option<&'static str>,
    /// What somebody is (or just was) doing with the graphics card.
    pub playing: Option<String>,
    pub on_battery: bool,
    /// Somebody is using this computer.
    pub in_use: bool,
}

impl Readings {
    /// What can be read at once, so launch can decide without blocking.
    pub fn quick() -> Self {
        Self {
            minute: Some(local_minute()),
            on_battery: crate::presence::on_battery(),
            in_use: !crate::presence::away(),
            ..Default::default()
        }
    }
}

/// `Ok(())` to share, or `Err(reason)` shown in the menu.
pub fn evaluate(rules: &ShareRules, now: Readings) -> Result<(), String> {
    if rules.hours_on && now.minute.is_some_and(|m| !rules.hours.contains(m)) {
        return Err(format!("Paused: outside {}", rules.hours.label()));
    }
    if rules.yield_battery && now.on_battery {
        return Err(format!("Paused: {} is on battery", crate::THIS_COMPUTER));
    }
    if let Some(why) = now.playing.filter(|_| rules.yield_games) {
        return Err(format!("Paused: {why}"));
    }
    if rules.only_away && now.in_use {
        return Err(IN_USE.into());
    }
    if let Some(why) = now.pressure.filter(|_| rules.yield_busy) {
        return Err(format!("Paused: {} is busy ({why})", crate::THIS_COMPUTER));
    }
    Ok(())
}

pub fn local_minute() -> u16 {
    use chrono::Timelike;
    let now = chrono::Local::now();
    (now.hour() * 60 + now.minute()) as u16
}

/// Debounces [`evaluate`]: the decision only changes after
/// [`STABLE_CHECKS`] consecutive agreeing checks.
#[derive(Debug, Clone)]
pub struct Gate {
    decided: Result<(), String>,
    candidate: Option<(bool, u32)>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            decided: Ok(()),
            candidate: None,
        }
    }
}

impl Gate {
    /// First reading decides at once (no flap at launch).
    pub fn starting(result: Result<(), String>) -> Self {
        Self {
            decided: result,
            candidate: None,
        }
    }

    pub fn allows(&self) -> bool {
        self.decided.is_ok()
    }

    pub fn status(&self) -> &Result<(), String> {
        &self.decided
    }

    /// Feed one check; returns true when the share/pause decision flipped.
    pub fn observe(&mut self, result: Result<(), String>) -> bool {
        let allow = result.is_ok();
        if allow == self.allows() {
            self.candidate = None;
            // Same decision, maybe a fresher reason.
            self.decided = result;
            return false;
        }
        let seen = match self.candidate {
            Some((a, n)) if a == allow => n + 1,
            _ => 1,
        };
        if seen >= STABLE_CHECKS {
            self.decided = result;
            self.candidate = None;
            true
        } else {
            self.candidate = Some((allow, seen));
            false
        }
    }
}

/// A reason to pause, look after look.
#[derive(Default)]
struct Seen {
    /// Seen at the last look too.
    before: bool,
    /// What is remembered, and when it was last seen.
    last: Option<(String, Instant)>,
}

impl Seen {
    /// What is seen now, or was within the last `keep`. A single look is not
    /// remembered: it would count again at the next one, and one short peak
    /// would pass for the [`STABLE_CHECKS`] it takes to pause.
    fn look(&mut self, seen: Option<String>, now: Instant, keep: Duration) -> Option<String> {
        self.last.take_if(|(_, at)| now.duration_since(*at) >= keep);
        if let Some(why) = seen.as_ref().filter(|_| self.before || self.last.is_some()) {
            self.last = Some((why.clone(), now));
        }
        self.before = seen.is_some();
        seen.or_else(|| self.last.as_ref().map(|(why, _)| why.clone()))
    }
}

/// Background sampler for the readings that need remembering.
#[derive(Default)]
pub struct Sampler {
    /// Last time this computer was seen under pressure, and why.
    busy: Option<(&'static str, Instant)>,
    games: crate::gaming::Watch,
    game: Seen,
    /// The last reading let sharing run, so this Mac is likely serving.
    sharing: bool,
}

impl Sampler {
    /// `root` holds `mesh-app.toml`, where the user says what is no game.
    pub fn new(root: std::path::PathBuf) -> Self {
        Self {
            games: crate::gaming::Watch::new(root),
            ..Self::default()
        }
    }

    pub fn sample(&mut self, rules: &ShareRules) -> Readings {
        let now = Instant::now();
        let mut readings = Readings::quick();
        if rules.yield_busy {
            let seen = crate::pressure::now(self.sharing);
            readings.pressure = self.pressure(seen, now);
        }
        if rules.yield_games {
            let seen = self.games.playing();
            readings.playing = self.game.look(seen, now, GAME_COOLDOWN);
        }
        readings
    }

    /// Pressure now, or within [`YIELD_COOLDOWN`] of the last sighting.
    fn pressure(&mut self, seen: Option<&'static str>, now: Instant) -> Option<&'static str> {
        if let Some(why) = seen {
            self.busy = Some((why, now));
        }
        self.busy
            .filter(|(_, at)| now.duration_since(*at) < YIELD_COOLDOWN)
            .map(|(why, _)| why)
    }

    /// Record whether the last reading let sharing run.
    pub fn set_sharing(&mut self, sharing: bool) {
        self.sharing = sharing;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(minute: u16) -> Readings {
        Readings {
            minute: Some(minute),
            ..Default::default()
        }
    }

    #[test]
    fn no_rules_always_share() {
        assert!(evaluate(&ShareRules::default(), read(0)).is_ok());
    }

    #[test]
    fn every_saved_rule_comes_back() {
        let rules = ShareRules::default();
        let changed = ShareRules {
            hours_on: !rules.hours_on,
            hours: parse_hours("8-18").unwrap(),
            yield_busy: !rules.yield_busy,
            yield_games: !rules.yield_games,
            yield_battery: !rules.yield_battery,
            only_away: !rules.only_away,
            stay_awake: !rules.stay_awake,
        };
        let saved = serde_json::to_string(&changed).unwrap();
        assert_eq!(serde_json::from_str::<ShareRules>(&saved).unwrap(), changed);
    }

    #[test]
    fn sharing_only_when_sunny_becomes_sharing_in_the_middle_of_the_day() {
        let load = |saved: &str| serde_json::from_str::<ShareRules>(saved).unwrap();
        let sunny = load(r#"{"spare_power":true,"location":{"lat":-33.87,"lon":151.21}}"#);
        assert!(evaluate(&sunny, read(12 * 60)).is_ok());
        assert_eq!(
            evaluate(&sunny, read(23 * 60)).unwrap_err(),
            "Paused: outside 10:00–15:00"
        );
        // Their own hours are kept, and so is the choice to switch them off.
        let both = load(r#"{"spare_power":true,"hours_on":true,"hours":{"start":480,"end":1080}}"#);
        assert_eq!(both.hours, parse_hours("8-18").unwrap());
        let off = ShareRules {
            hours_on: false,
            ..sunny
        };
        assert_eq!(load(&serde_json::to_string(&off).unwrap()), off);
        assert_eq!(load(r#"{"spare_power":false}"#), ShareRules::default());
    }

    #[test]
    fn hours_window_including_overnight() {
        let mut rules = ShareRules {
            hours_on: true,
            ..Default::default()
        };
        assert!(evaluate(&rules, read(11 * 60)).is_ok());
        assert_eq!(
            evaluate(&rules, read(16 * 60)).unwrap_err(),
            "Paused: outside 10:00–15:00"
        );
        rules.hours = parse_hours("22:00-6").unwrap();
        assert!(rules.hours.contains(23 * 60) && rules.hours.contains(60));
        assert!(!rules.hours.contains(12 * 60));
        assert!(parse_hours("9").is_err() && parse_hours("10-10").is_err());
        assert!(parse_hours("25:00-3:00").is_err());
    }

    #[test]
    fn busy_mac_pauses_only_when_asked_and_cools_down() {
        let mut rules = ShareRules::default();
        let busy = Readings {
            pressure: Some("memory pressure"),
            ..read(0)
        };
        assert!(evaluate(&rules, busy.clone()).is_ok(), "rule off");
        rules.yield_busy = true;
        assert!(rules.any());
        assert_eq!(
            evaluate(&rules, busy).unwrap_err(),
            format!("Paused: {} is busy (memory pressure)", crate::THIS_COMPUTER)
        );

        let mut sampler = Sampler::default();
        let t0 = Instant::now();
        assert_eq!(sampler.pressure(None, t0), None);
        assert_eq!(
            sampler.pressure(Some("running hot"), t0),
            Some("running hot")
        );
        let calm = t0 + YIELD_COOLDOWN - Duration::from_secs(1);
        assert_eq!(sampler.pressure(None, calm), Some("running hot"));
        assert_eq!(sampler.pressure(None, t0 + YIELD_COOLDOWN), None);
    }

    #[test]
    fn one_short_peak_does_not_pause_and_a_game_seen_twice_does() {
        let game = Some("a game is running");
        let rules = ShareRules {
            yield_games: true,
            ..Default::default()
        };
        // One look every five seconds, as the app takes them.
        let pauses = |looks: &[Option<&'static str>]| {
            let (mut seen, mut gate) = (Seen::default(), Gate::default());
            let mut now = Instant::now();
            for look in looks {
                now += Duration::from_secs(5);
                let playing = seen.look(look.map(String::from), now, GAME_COOLDOWN);
                gate.observe(evaluate(&rules, Readings { playing, ..read(0) }));
            }
            !gate.allows()
        };
        assert!(!pauses(&[game]));
        assert!(!pauses(&[game, None, None, None]));
        assert!(!pauses(&[game, None, game, None]));
        assert!(pauses(&[game, game]));
        // Quiet for a moment, as while a level loads.
        assert!(pauses(&[game, game, None, None, None]));
    }

    #[test]
    fn games_battery_and_presence_pause_only_when_asked() {
        let off = ShareRules {
            yield_games: false,
            yield_battery: false,
            ..Default::default()
        };
        assert!(!off.any());
        let now = Readings {
            playing: Some("a game is running (eldenring)".into()),
            on_battery: true,
            in_use: true,
            ..read(0)
        };
        assert!(evaluate(&off, now.clone()).is_ok());
        let with = |change: fn(&mut ShareRules)| {
            let mut rules = off.clone();
            change(&mut rules);
            assert!(rules.any());
            assert!(evaluate(&rules, read(0)).is_ok(), "nothing to pause for");
            evaluate(&rules, now.clone()).unwrap_err()
        };
        assert_eq!(
            with(|r| r.yield_games = true),
            "Paused: a game is running (eldenring)"
        );
        assert_eq!(
            with(|r| r.yield_battery = true),
            format!("Paused: {} is on battery", crate::THIS_COMPUTER)
        );
        assert_eq!(
            with(|r| r.only_away = true),
            "Paused: shares when you are away"
        );
    }

    #[test]
    fn older_settings_without_yield_still_load() {
        let rules: ShareRules = serde_json::from_str(r#"{"hours_on":true}"#).unwrap();
        assert!(!rules.yield_busy);
    }

    #[test]
    fn gate_needs_consecutive_agreement() {
        let mut g = Gate::starting(Ok(()));
        assert!(!g.observe(Err("x".into())));
        assert!(g.allows());
        assert!(!g.observe(Ok(())), "a single agreeing check resets");
        assert!(!g.observe(Err("x".into())));
        assert!(g.observe(Err("x".into())));
        assert!(!g.allows());
    }
}
