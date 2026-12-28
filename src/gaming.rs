//! Is somebody playing on this PC? A program a game store installed, a game
//! in exclusive full screen, or any other program that keeps the graphics
//! card busy: that last one also sees emulators and games from elsewhere.
//! Read from Windows; no other system is looked at.

/// Whether games can be seen here at all.
pub const SUPPORTED: bool = cfg!(windows);

/// Folders game stores install into, compared without case. The stores' own
/// launchers and tools live elsewhere or are left out below.
#[cfg(any(windows, test))]
const LIBRARIES: [&str; 8] = [
    r"\steamapps\common\",
    r"\epic games\",
    r"\gog galaxy\games\",
    r"\gog games\",
    r"\xboxgames\",
    r"\ea games\",
    r"\ubisoft game launcher\games\",
    r"\riot games\",
];

/// Programs in those folders that are not games.
#[cfg(any(windows, test))]
const NOT_IN_LIBRARIES: [&str; 15] = [
    r"\steamapps\common\steamworks shared\",
    r"\steamapps\common\steamvr\",
    r"\steamapps\common\wallpaper_engine\",
    r"\steamapps\common\obs studio\",
    r"\steamapps\common\blender\",
    r"\steamapps\common\krita\",
    r"\steamapps\common\sharex\",
    r"\steamapps\common\displayfusion\",
    r"\steamapps\common\fences\",
    r"\steamapps\common\soundpad\",
    r"\epic games\launcher\",
    r"\epic games\epic online services\",
    r"\epic games\directxredist\",
    r"\epic games\ue_",
    r"\riot games\riot client\",
];

/// Whether a game store installed the program at `path`.
#[cfg(any(windows, test))]
fn is_game(path: &str) -> bool {
    let path = path.replace('/', r"\").to_ascii_lowercase();
    LIBRARIES.iter().any(|folder| path.contains(folder))
        && !NOT_IN_LIBRARIES.iter().any(|folder| path.contains(folder))
}

/// How much of one engine of the card a program must use to count as busy, in
/// percent. The desktop itself stays under 2; a game measured on an RTX 4070
/// Ti held 42 to 70.
#[cfg(any(windows, test))]
const BUSY_PERCENT: f64 = 15.0;

/// The engines real work runs on. Copy and video engines are left out: a film
/// in a browser is not a game.
#[cfg(any(windows, test))]
const BUSY_ENGINES: [&str; 4] = ["3D", "Compute", "Cuda", "Graphics"];

/// Programs that draw all day without being games: the desktop, browsers,
/// calls, players, editors, stores and animated wallpapers. `not_games` in
/// `mesh-app.toml` adds the user's own.
#[cfg(any(windows, test))]
const NOT_GAMES: &[&str] = &[
    "dwm.exe",
    "explorer.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "textinputhost.exe",
    "taskmgr.exe",
    "windowsterminal.exe",
    "photos.exe",
    "chrome.exe",
    "msedge.exe",
    "msedgewebview2.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "arc.exe",
    "discord.exe",
    "ms-teams.exe",
    "teams.exe",
    "zoom.exe",
    "slack.exe",
    "telegram.exe",
    "obs64.exe",
    "spotify.exe",
    "vlc.exe",
    "mpv.exe",
    "code.exe",
    "cursor.exe",
    "claude.exe",
    "chatgpt.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "eadesktop.exe",
    "galaxyclient.exe",
    "battle.net.exe",
    "wallpaper32.exe",
    "wallpaper64.exe",
    "lively.exe",
];

/// Mesh's own work, in this app or in an engine installed beside it, must
/// never look like a game, or sharing would pause itself. A screen saver runs
/// when nobody is there.
#[cfg(any(windows, test))]
fn is_left_out(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    NOT_GAMES.contains(&program.as_str())
        || program.ends_with(".scr")
        || ["mesh-", "skippy", "llama"]
            .iter()
            .any(|ours| program.starts_with(ours))
}

/// The program that holds the whole screen, unless it is known not to be a
/// game: a browser or a player can take it too.
#[cfg(any(windows, test))]
fn full_screen_game(
    holder: Option<u32>,
    programs: &std::collections::HashMap<u32, String>,
) -> Option<String> {
    let program = programs.get(&holder?)?;
    (!is_left_out(program)).then(|| program.clone())
}

/// Whether the user said that `program` is not a game, as `name.exe` or `name`.
#[cfg(any(windows, test))]
fn is_declared(program: &str, not_games: &[String]) -> bool {
    let name = |text: &str| {
        let text = text.trim().to_lowercase();
        text.trim_end_matches(".exe").to_string()
    };
    not_games.iter().any(|other| name(other) == name(program))
}

/// The process, card and engine in a counter's name, such as
/// `pid_1234_luid_0x00000000_0x0000D1E5_phys_0_eng_0_engtype_3D`.
#[cfg(any(windows, test))]
fn parse_counter(name: &str) -> Option<(u32, Option<u64>, &str)> {
    let (pid, rest) = name.strip_prefix("pid_")?.split_once('_')?;
    Some((
        pid.parse().ok()?,
        parse_card(rest),
        rest.rsplit_once("_engtype_")?.1,
    ))
}

#[cfg(any(windows, test))]
fn parse_card(rest: &str) -> Option<u64> {
    let mut halves = rest.strip_prefix("luid_0x")?.split('_');
    let high = u64::from_str_radix(halves.next()?, 16).ok()?;
    let low = u64::from_str_radix(halves.next()?.strip_prefix("0x")?, 16).ok()?;
    Some((high << 32) | low)
}

/// A program in `samples` busy enough to be a game, on `card` when it is
/// known. One that `program_of` cannot name does not count: it left while it
/// was being read, or the user declared it.
#[cfg(any(windows, test))]
fn busy_program(
    samples: &[(String, f64)],
    card: Option<u64>,
    program_of: impl Fn(u32) -> Option<String>,
) -> Option<String> {
    let busy = samples
        .iter()
        .filter(|(_, percent)| *percent >= BUSY_PERCENT);
    busy.filter_map(|(name, _)| parse_counter(name))
        .filter(|(_, _, engine)| BUSY_ENGINES.iter().any(|kind| engine.starts_with(kind)))
        .filter(|(_, on, _)| card.is_none() || on.is_none() || *on == card)
        .filter_map(|(pid, ..)| program_of(pid))
        .find(|program| !is_left_out(program))
}

/// Looks for a game, time after time: how busy the card is only exists between
/// two readings.
#[derive(Default)]
pub struct Watch {
    #[cfg(windows)]
    counters: Option<imp::Counters>,
    /// Where `mesh-app.toml` is.
    #[cfg(windows)]
    root: std::path::PathBuf,
    /// Programs the user says there are not games.
    #[cfg(windows)]
    not_games: Vec<String>,
    /// Programs the log already names.
    #[cfg(windows)]
    named: Vec<String>,
    /// The log says that the counters cannot be read.
    #[cfg(windows)]
    blind: bool,
}

impl Watch {
    #[cfg(windows)]
    pub fn new(root: std::path::PathBuf) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    #[cfg(not(windows))]
    pub fn new(_root: std::path::PathBuf) -> Self {
        Self {}
    }

    /// What somebody is doing with the card, for the "Paused: …" line. It names
    /// the program: should that not be a game, it is what to close, or to add to
    /// `not_games`.
    #[cfg(windows)]
    pub fn playing(&mut self) -> Option<String> {
        let (mut program, mut why) = self.look()?;
        // Read only now, and each time: a program added to the list ends the
        // pause, without closing Mesh first.
        let config = crate::app_config::AppConfig::read(&self.root);
        if let Ok(Some(config)) = config {
            if config.not_games != self.not_games {
                self.not_games = config.not_games;
                (program, why) = self.look()?;
            }
        }
        let name = program.strip_suffix(".exe").unwrap_or(&program);
        let line = format!("{why} ({name})");
        if !self.named.contains(&program) {
            eprintln!("{program} can pause sharing: {why}");
            self.named.push(program);
        }
        Some(line)
    }

    #[cfg(windows)]
    fn look(&mut self) -> Option<(String, &'static str)> {
        let mut programs = imp::programs();
        programs.retain(|_, program| !is_declared(program, &self.not_games));
        let game = full_screen_game(imp::exclusive_full_screen(), &programs)
            .or_else(|| imp::library_game(&programs));
        if let Some(program) = game {
            return Some((program, "a game is running"));
        }
        let Some(counters) = &mut self.counters else {
            self.counters = imp::Counters::open();
            if self.counters.is_none() && !self.blind {
                self.blind = true;
                eprintln!("Windows does not say how busy the graphics card is: only games from a store, or in full screen, pause sharing");
            }
            return None;
        };
        let Some(samples) = counters.read() else {
            // Opened again next time.
            self.counters = None;
            return None;
        };
        let busy = |card| busy_program(&samples, card, |pid| programs.get(&pid).cloned());
        busy(None)?;
        // Asked again each time: a driver update gives the card a new number.
        // Often a game too, but a video editor looks the same from here.
        busy(crate::model_selection::serving_card())
            .map(|program| (program, "another program needs the graphics card"))
    }

    #[cfg(not(windows))]
    pub fn playing(&mut self) -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
        PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId,
        IsWindowVisible, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
    };

    /// The file name of every running program, by process id.
    pub fn programs() -> HashMap<u32, String> {
        let mut programs = HashMap::new();
        // SAFETY: plain call; the handle is checked and closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return programs;
        }
        // SAFETY: an all-zero PROCESSENTRY32W is valid; its size is set next.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: `snapshot` is open and `entry` has its size set.
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while more {
            let name = entry.szExeFile.split(|unit| *unit == 0).next();
            programs.insert(
                entry.th32ProcessID,
                String::from_utf16_lossy(name.unwrap_or_default()),
            );
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }
        // SAFETY: `snapshot` is open and closed only here.
        unsafe { CloseHandle(snapshot) };
        programs
    }

    /// Where a program was started from; `None` for one that cannot be opened,
    /// which is another user's or the system's.
    fn path_of(pid: u32) -> Option<String> {
        // SAFETY: plain call; the handle is checked and closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: `process` is open and `buffer` holds `len` units.
        let ok = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len)
        } != 0;
        // SAFETY: `process` is open and closed only here.
        unsafe { CloseHandle(process) };
        ok.then(|| String::from_utf16_lossy(&buffer[..len as usize]))
    }

    /// The programs that have a window, on the screen or minimized. A game
    /// always does. A tool from the same store that stays beside the clock,
    /// such as ShareX, does not.
    fn with_a_window() -> HashSet<u32> {
        unsafe extern "system" fn note(window: HWND, found: LPARAM) -> BOOL {
            let mut pid = 0;
            // SAFETY: Windows gives a window it knows, and `found` is the set
            // below, which nothing else uses until EnumWindows returns.
            unsafe {
                let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
                if IsWindowVisible(window) != 0 && style & WS_EX_TOOLWINDOW == 0 {
                    GetWindowThreadProcessId(window, &mut pid);
                    (*(found as *mut HashSet<u32>)).insert(pid);
                }
            }
            1
        }
        let mut found = HashSet::new();
        // SAFETY: `note` only runs during this call, and `found` outlives it.
        unsafe { EnumWindows(Some(note), &raw mut found as LPARAM) };
        found
    }

    pub fn library_game(programs: &HashMap<u32, String>) -> Option<String> {
        let with_a_window = with_a_window();
        programs
            .iter()
            .filter(|(pid, program)| with_a_window.contains(pid) && !super::is_left_out(program))
            .find(|(pid, _)| path_of(**pid).is_some_and(|path| super::is_game(&path)))
            .map(|(_, program)| program.clone())
    }

    /// The Direct3D program that holds the whole screen. A borderless window
    /// or a film does not count.
    pub fn exclusive_full_screen() -> Option<u32> {
        let mut state = 0;
        // SAFETY: `state` is a valid out pointer.
        let ok = unsafe { SHQueryUserNotificationState(&mut state) } == 0;
        if !ok || state != QUNS_RUNNING_D3D_FULL_SCREEN {
            return None;
        }
        // Stays 0, which `programs` lists too, when Windows does not say.
        let mut pid = 0;
        // SAFETY: a null window is refused; `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
        Some(pid)
    }

    /// How busy each program keeps each engine of the graphics card: the
    /// counters Task Manager shows.
    pub struct Counters {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
    }

    impl Counters {
        pub fn open() -> Option<Self> {
            let path: Vec<u16> = r"\GPU Engine(*)\Utilization Percentage"
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut query: PDH_HQUERY = std::ptr::null_mut();
            // SAFETY: out-parameter call; a null source means live data.
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
                return None;
            }
            // From here on, dropping `counters` closes the query.
            let mut counters = Self {
                query,
                counter: std::ptr::null_mut(),
            };
            // SAFETY: `query` is open and `path` is NUL-terminated.
            let added =
                unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counters.counter) };
            // SAFETY: `query` is open. A rate needs a first reading.
            (added == 0 && unsafe { PdhCollectQueryData(query) } == 0).then_some(counters)
        }

        /// Every counter and its value since the last reading.
        pub fn read(&mut self) -> Option<Vec<(String, f64)>> {
            // SAFETY: the query is open.
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            // SAFETY: a null buffer of size 0 asks for the size needed.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    std::ptr::null_mut(),
                )
            };
            if status != PDH_MORE_DATA {
                // No engine in use at all reads as an empty list.
                return (status == 0).then(Vec::new);
            }
            // u64 elements align the buffer for the items it receives.
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            // SAFETY: `buffer` holds `size` bytes, aligned for the items.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    items,
                )
            };
            if status != 0 {
                return None;
            }
            // SAFETY: PDH wrote `count` items at the start of `buffer`; their
            // names are NUL-terminated and point into it, and it is alive.
            let samples = unsafe { std::slice::from_raw_parts(items, count as usize) }
                .iter()
                .filter(|item| {
                    item.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA && !item.szName.is_null()
                })
                .map(|item| unsafe {
                    let mut len = 0;
                    while *item.szName.add(len) != 0 {
                        len += 1;
                    }
                    let name = std::slice::from_raw_parts(item.szName, len);
                    (
                        String::from_utf16_lossy(name),
                        item.FmtValue.Anonymous.doubleValue,
                    )
                })
                .collect();
            Some(samples)
        }
    }

    impl Drop for Counters {
        fn drop(&mut self) {
            // SAFETY: the query is open and closed only here.
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_from_every_store_count_but_not_their_launchers() {
        for path in [
            r"D:\SteamLibrary\steamapps\common\Elden Ring\Game\eldenring.exe",
            r"C:\Program Files\Epic Games\Fortnite\Binaries\Win64\FortniteClient.exe",
            r"C:\Program Files (x86)\GOG Galaxy\Games\Witcher 3\bin\x64\witcher3.exe",
            r"E:\XboxGames\Forza Horizon 5\Content\ForzaHorizon5.exe",
            r"C:\Program Files\EA Games\Battlefield 2042\BF2042.exe",
            r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\games\Far Cry 6\FarCry6.exe",
            r"C:\Riot Games\VALORANT\live\VALORANT.exe",
            "c:/program files (x86)/steam/steamapps/common/game/game.exe",
        ] {
            assert!(is_game(path), "{path}");
        }
        for path in [
            r"C:\Program Files (x86)\Steam\steam.exe",
            r"C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\wallpaper64.exe",
            r"C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\vrserver.exe",
            r"C:\Program Files (x86)\Steam\steamapps\common\ShareX\ShareX.exe",
            r"C:\Program Files (x86)\Epic Games\Launcher\Portal\EpicGamesLauncher.exe",
            r"C:\Program Files\Epic Games\UE_5.6\Engine\Binaries\Win64\UnrealEditor.exe",
            r"C:\Riot Games\Riot Client\RiotClientServices.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ] {
            assert!(!is_game(path), "{path}");
        }
    }

    #[test]
    fn a_busy_card_is_a_game_unless_it_is_mesh_the_desktop_or_a_browser() {
        let program = |pid| match pid {
            1 => Some("MoonSweepers.exe".to_string()),
            // An Android game in Google Play Games.
            2 => Some("crosvm.exe".to_string()),
            3 => Some("Mesh-Tray.exe".to_string()),
            4 => Some("mesh-llm.exe".to_string()),
            5 => Some("dwm.exe".to_string()),
            6 => Some("chrome.exe".to_string()),
            7 => Some("wallpaper64.exe".to_string()),
            8 => Some("ms-teams.exe".to_string()),
            9 => Some("Mystify.scr".to_string()),
            _ => None,
        };
        let busy = |pid: u32, engine: &str, percent: f64| {
            let name =
                format!("pid_{pid}_luid_0x00000000_0x0000D1E5_phys_0_eng_0_engtype_{engine}");
            busy_program(&[(name, percent)], None, program).is_some()
        };
        assert!(busy(1, "3D", 42.));
        assert!(busy(2, "3D", BUSY_PERCENT));
        assert!(!busy(1, "3D", BUSY_PERCENT - 0.1));
        assert!(!busy(1, "VideoDecode", 60.));
        for pid in 3..=10 {
            assert!(!busy(pid, "3D", 95.), "{pid}");
        }
        assert_eq!(busy_program(&[("_Total".into(), 99.)], None, program), None);
    }

    #[test]
    fn a_player_or_a_browser_in_full_screen_is_not_a_game() {
        let programs = ["eldenring.exe", "VLC.exe", "chrome.exe", "mesh-panel.exe"];
        let programs = (1..)
            .zip(programs.map(String::from))
            .collect::<std::collections::HashMap<u32, _>>();
        let game = |pid| full_screen_game(pid, &programs);
        assert_eq!(game(Some(1)).as_deref(), Some("eldenring.exe"));
        for pid in [Some(2), Some(3), Some(4), Some(99), None] {
            assert_eq!(game(pid), None, "{pid:?}");
        }
    }

    #[test]
    fn only_the_card_the_engine_works_on_counts_when_it_is_known() {
        let sample = |luid: &str| {
            [(
                format!("pid_7_luid_{luid}_phys_0_eng_0_engtype_3D"),
                60.0_f64,
            )]
        };
        let game = |_| Some("game.exe".to_string());
        let card = 0x1_0000_D1E5;
        let on = sample("0x00000001_0x0000D1E5");
        let elsewhere = sample("0x00000000_0x0000F21C");
        assert!(busy_program(&on, Some(card), game).is_some());
        assert!(busy_program(&elsewhere, Some(card), game).is_none());
        // In doubt, every card counts.
        assert!(busy_program(&elsewhere, None, game).is_some());
        assert!(busy_program(&sample("unknown"), Some(card), game).is_some());
    }

    #[test]
    fn a_program_the_user_declared_is_not_a_game() {
        let declared = ["Photoshop.exe".to_string(), " resolve ".to_string()];
        assert!(is_declared("photoshop.exe", &declared));
        assert!(is_declared("Resolve.exe", &declared));
        assert!(!is_declared("eldenring.exe", &declared));
        assert!(!is_declared("eldenring.exe", &[]));
    }

    #[test]
    fn looking_at_this_machine_does_not_fail() {
        let mut watch = Watch::default();
        let _ = watch.playing();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let start = std::time::Instant::now();
        let playing = watch.playing();
        println!("playing: {playing:?}, read in {:?}", start.elapsed());
    }
}
