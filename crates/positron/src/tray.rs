//! The optional tray app: one hidden window, one timer and a native menu.
//!
//! Between samples the process sleeps in `GetMessageW`. A sample reads system
//! memory and which windows are out of sight, and nothing else. A full scan
//! runs only when the user asks for one, when usage has stayed above the
//! target, or when it is above the target and an app is ready to compress.

use std::cell::RefCell;
use std::io;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{CreateMutexW, CREATE_NEW_CONSOLE};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON,
    NIIF_NOSOUND, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
    NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetSystemMetrics, KillTimer,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetCoalescableTimer, SetForegroundWindow, TrackPopupMenuEx, HICON, HMENU, IMAGE_ICON,
    LR_DEFAULTCOLOR, MF_CHECKED, MF_DISABLED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, SM_CXICON, SM_CXSMICON, TPM_BOTTOMALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_MOUSEMOVE, WM_NULL, WM_POWERBROADCAST,
    WM_TIMER, WM_USER, WNDCLASSW, WS_OVERLAPPED,
};

use crate::apps::{self, WebApp};
use crate::browser::{self, BrowserId};
use crate::com::Com;
use crate::compress::{self, Round};
use crate::detect::Kind;
use crate::dialog::{resource, tell, Dialog, CANCEL};
use crate::idle::Idle;
use crate::install;
use crate::memory::{self, human};
use crate::report;
use crate::scan::{self, Scan};
use crate::settings::{self, Settings};
use crate::shortcut;
use crate::switch::{self, End, Outcome, Steps, Target, PATIENCE};
use crate::watch::{Watch, INTERVAL_MS};
use crate::win::wide;

/// Window class of the tray app, also used to find it and ask it to exit.
pub const TRAY_CLASS: &str = "PositronRamTray";

const MSG_ICON: u32 = WM_APP + 1;
/// Sent by a second copy of the tray app: show the menu.
const MSG_SHOW: u32 = WM_APP + 2;
/// Sent after another Positron program changed the settings.
const MSG_SETTINGS: u32 = WM_APP + 3;
/// `NINF_KEY` added to `NIN_SELECT`: chosen with the keyboard.
const NIN_KEYSELECT: u32 = WM_USER + 1;

const TIMER: usize = 1;
/// Lets Windows align our wake-up with others.
const TIMER_TOLERANCE_MS: u32 = 1000;
const ICON_ID: u32 = 1;
const ICON_NORMAL: u16 = 1;
const ICON_HIGH: u16 = 2;
const MENU_APPS: usize = 8;
/// Time for RAM to settle after one app was compressed, before the next.
const BETWEEN_ROUNDS_MS: u64 = 60_000;

/// Tells a running tray app to read its settings again.
pub fn announce_settings() {
    let class = wide(TRAY_CLASS);
    // SAFETY: the class name is null-terminated; a null result is checked.
    unsafe {
        let window = FindWindowW(class.as_ptr(), null());
        if !window.is_null() {
            PostMessageW(window, MSG_SETTINGS, 0, 0);
        }
    }
}

struct State {
    window: HWND,
    taskbar_created: u32,
    icons: [HICON; 2],
    /// Loaded for the first notification, then kept.
    large_icon: Option<HICON>,
    tip_updated: u64,
    high: bool,
    paused: bool,
    menu_open: bool,
    settings: Settings,
    watch: Watch,
    idle: Idle,
    /// A round is running in the background.
    compressing: bool,
    next_round: u64,
    /// The app that was compressed last, and when.
    compressed: Option<(String, u64)>,
}

/// The result of a round and when it ended, for the next sample to collect. It
/// is not sent as a window message, because another program could imitate one.
static ROUND: Mutex<Option<(Round, u64)>> = Mutex::new(None);

/// Counts the times that a round already running had to stop. A round does
/// nothing more once this differs from when it started.
static CANCELLED: AtomicU32 = AtomicU32::new(0);

fn cancel_round() {
    CANCELLED.fetch_add(1, Ordering::AcqRel);
}

thread_local! {
    /// Only the window's own thread touches this. Never hold a borrow across a
    /// call that can run the message loop.
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T>(use_state: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|state| state.try_borrow_mut().ok()?.as_mut().map(use_state))
}

fn now() -> u64 {
    // SAFETY: no arguments, cannot fail. This clock keeps counting during sleep.
    unsafe { GetTickCount64() }
}

fn load_icon(id: u16, metric: i32) -> HICON {
    // SAFETY: loads a numbered icon from this program; a null result shows no icon.
    unsafe {
        let size = GetSystemMetrics(metric);
        LoadImageW(GetModuleHandleW(null()), resource(id), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
    }
}

/// Copies text into a fixed Windows buffer, always leaving a terminator.
fn fill<const N: usize>(buffer: &mut [u16; N], text: &str) {
    let mut used = 0;
    for c in text.chars() {
        if used + c.len_utf16() >= N {
            break;
        }
        used += c.encode_utf16(&mut buffer[used..]).len();
    }
    buffer[used..].fill(0);
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

impl State {
    fn tip(&self) -> String {
        let reading = memory::physical()
            .map(|m| report::headline(&m, self.settings.target))
            .unwrap_or_else(|_| "RAM use is not available".into());
        if self.paused {
            format!("Positron (paused)\n{reading}")
        } else {
            format!("Positron\n{reading}")
        }
    }

    fn add_icon(&self) {
        let mut data = icon_data(self.window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = MSG_ICON;
        data.hIcon = self.icons[usize::from(self.high)];
        fill(&mut data.szTip, &self.tip());
        data.Anonymous = NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 };
        // SAFETY: `data` is fully initialised and only read during the calls.
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &data);
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    /// Refreshes the tooltip while the pointer is over the icon. Every pointer
    /// movement asks for it, so it is limited to once a second.
    fn refresh_tip(&mut self) {
        let now = now();
        if now.saturating_sub(self.tip_updated) >= 1000 {
            self.tip_updated = now;
            self.update_tip();
        }
    }

    fn update_tip(&self) {
        let mut data = icon_data(self.window);
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        fill(&mut data.szTip, &self.tip());
        // SAFETY: as in `add_icon`.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// Changes the icon only when the state changes, with a small margin so a
    /// reading that hovers at the target does not make it flicker.
    fn show_level(&mut self, percent: f64) {
        let target = f64::from(self.settings.target);
        let high = percent > if self.high { target - 2.0 } else { target };
        if high != self.high {
            self.high = high;
            let mut data = icon_data(self.window);
            data.uFlags = NIF_ICON;
            data.hIcon = self.icons[usize::from(high)];
            // SAFETY: as in `add_icon`.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        }
    }

    fn start_timer(&self) {
        // SAFETY: the window belongs to this thread; no callback is used.
        unsafe {
            SetCoalescableTimer(self.window, TIMER, INTERVAL_MS as u32, None, TIMER_TOLERANCE_MS)
        };
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.watch.reset();
        self.idle.reset();
        if paused {
            cancel_round();
            // No timer means no wake-ups at all while paused.
            // SAFETY: the timer belongs to this window.
            unsafe { KillTimer(self.window, TIMER) };
        } else {
            self.start_timer();
        }
        self.update_tip();
    }

    fn use_settings(&mut self, settings: Settings) {
        if settings.target != self.settings.target {
            self.watch = Watch::new(settings.target);
        }
        if !settings.compresses() {
            self.idle = Idle::default();
        }
        if (settings.compresses(), &settings.never_compress)
            != (self.settings.compresses(), &self.settings.never_compress)
        {
            cancel_round();
        }
        self.settings = settings;
    }

    /// Takes in the result of the last round. Returns the app it compressed if
    /// the user has not been told yet that Positron does this.
    fn finish_round(&mut self) -> Option<String> {
        let (round, ended) = ROUND.lock().ok()?.take()?;
        self.compressing = false;
        self.next_round = ended + BETWEEN_ROUNDS_MS;
        round.settled.iter().for_each(|&pid| self.idle.settle(pid));
        round.postponed.iter().for_each(|&pid| self.idle.postpone(pid, ended));
        let name = round.compressed?.name;
        self.compressed = Some((name.clone(), ended));
        self.settings.compress.is_none().then_some(name)
    }

    /// The processes to look into now, if this is a good moment, and the ones
    /// that are not ready yet.
    fn due_round(&mut self, away: &[u32], now: u64, percent: f64) -> Option<[Vec<u32>; 2]> {
        let due = self.idle.sample(now, away);
        let ready = !due.is_empty()
            && !self.compressing
            && now >= self.next_round
            && percent > f64::from(self.settings.target)
            && !compress::on_battery();
        self.compressing |= ready;
        ready.then(|| [due, self.idle.waiting(now)])
    }
}

fn notify(title: &str, text: &str) {
    with(|state| {
        let large = *state.large_icon.get_or_insert_with(|| load_icon(ICON_NORMAL, SM_CXICON));
        let mut data = icon_data(state.window);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        data.hBalloonIcon = large;
        fill(&mut data.szInfoTitle, title);
        fill(&mut data.szInfo, text);
        // SAFETY: as in `add_icon`.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    });
}

fn on_timer() {
    // Any program can post a timer message. It must not wake a paused Positron.
    if with(|state| state.paused) != Some(false) {
        return;
    }
    let Ok(memory) = memory::physical() else {
        return;
    };
    let percent = memory.percent();
    let due = with(|state| {
        state.show_level(percent);
        state.watch.sample(now(), percent).then(|| state.settings.clone())
    });
    if let Some(Some(settings)) = due {
        if let Ok(scan) = scan::run() {
            let (title, text) = report::notification(&scan, &settings);
            notify(&title, &text);
        }
    }
    compress_when_ready(percent);
}

/// Follows which apps are out of sight and starts a round when one is ready.
fn compress_when_ready(percent: f64) {
    if let Some(name) = with(State::finish_round).flatten() {
        notify(&format!("Positron compressed {name}"), report::FIRST_COMPRESSION);
        // Saying it once is enough, so remember that it was said.
        let told = settings::update(|s| s.compress = s.compress.or(Some(true)));
        with(|state| match told {
            Ok(settings) => state.use_settings(settings),
            Err(_) => state.settings.compress = Some(true),
        });
    }
    if with(|state| state.settings.compresses()) != Some(true) {
        return;
    }
    let away = compress::out_of_sight();
    let start = with(|state| {
        state.due_round(&away, now(), percent).map(|pids| (pids, state.settings.clone()))
    });
    let Some(Some(([due, waiting], settings))) = start else {
        return;
    };
    let cancelled = CANCELLED.load(Ordering::Acquire);
    let started = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
        let _com = Com::new();
        let wanted = || CANCELLED.load(Ordering::Acquire) == cancelled;
        let round = compress::round(&due, &waiting, &settings, wanted);
        if let Ok(mut slot) = ROUND.lock() {
            *slot = Some((round, now()));
        }
    });
    if started.is_err() {
        with(|state| state.compressing = false);
    }
}

#[derive(Clone)]
enum Action {
    Scan,
    Switch(WebApp),
    Open(WebApp),
    Shortcut(WebApp),
    Compare(WebApp),
    AddApp,
    Pause,
    CompressNow,
    Compress(bool),
    NeverCompress(String, bool),
    Target(u8),
    Browser(BrowserId),
    StartAtLogin(bool),
    StartupApps,
    Exit,
}

/// A popup menu that remembers what each item does.
struct Menu {
    handle: HMENU,
}

struct Actions(Vec<Action>);

impl Menu {
    fn new() -> Self {
        // SAFETY: no arguments; a null menu makes later calls fail harmlessly.
        Self { handle: unsafe { CreatePopupMenu() } }
    }

    fn append(&self, flags: u32, id: usize, text: &str) {
        // A single ampersand would underline the next letter.
        let text = wide(&text.replace('&', "&&"));
        // SAFETY: the menu is live and Windows copies the text.
        unsafe { AppendMenuW(self.handle, flags | MF_STRING, id, text.as_ptr()) };
    }

    fn label(&self, text: &str) {
        self.append(MF_DISABLED, 0, text);
    }

    fn item(&self, actions: &mut Actions, text: &str, checked: bool, action: Action) {
        actions.0.push(action);
        self.append(if checked { MF_CHECKED } else { 0 }, actions.0.len(), text);
    }

    fn separator(&self) {
        // SAFETY: the menu is live; separators ignore the other arguments.
        unsafe { AppendMenuW(self.handle, MF_SEPARATOR, 0, null()) };
    }

    /// Hands a submenu over to this menu, which then destroys it.
    fn submenu(&self, text: &str, child: Self) {
        self.append(MF_POPUP, child.handle as usize, text);
    }
}

fn app_menu(actions: &mut Actions, app: &WebApp, running: bool) -> Menu {
    let menu = Menu::new();
    if running {
        menu.item(actions, "Switch to the browser…", false, Action::Switch(app.clone()));
    }
    menu.item(actions, "Open web version", false, Action::Open(app.clone()));
    menu.item(actions, "Add Start menu shortcut", false, Action::Shortcut(app.clone()));
    menu.item(actions, "Compare RAM use…", false, Action::Compare(app.clone()));
    menu
}

fn build_menu(
    scan: Option<&Scan>,
    settings: &Settings,
    paused: bool,
    compressed: Option<&str>,
) -> (Menu, Actions) {
    let mut actions = Actions(Vec::new());
    let menu = Menu::new();
    let apps = apps::all(settings);

    if let Ok(memory) = memory::physical() {
        menu.label(&report::headline(&memory, settings.target));
        if let Some(line) = compressed {
            menu.label(line);
        }
        menu.separator();
    }
    if let Some(scan) = scan {
        menu.label("Largest apps by private RAM");
        for group in scan.groups.iter().take(MENU_APPS) {
            let mark = report::mark(group).trim();
            let line = format!("{}\t{mark}{}", group.name, human(group.private_ws));
            let app = apps.iter().find(|a| a.matches(group));
            let electron = matches!(group.verdict.kind, Kind::Electron(_));
            if app.is_none() && !electron {
                menu.label(&line);
                continue;
            }
            let child = match app {
                Some(app) => app_menu(&mut actions, app, true),
                None => Menu::new(),
            };
            if let Kind::Electron(confidence) = group.verdict.kind {
                if app.is_some() {
                    child.separator();
                } else {
                    child.item(&mut actions, "Add its web version…", false, Action::AddApp);
                    child.separator();
                }
                child.label(&format!("Electron app, {} confidence:", confidence.label()));
                for reason in &group.verdict.reasons {
                    child.label(reason);
                }
                if group.verdict.kind.is_electron() && settings.compresses() {
                    let program = compress::program(group);
                    let allowed = !settings.never_compress.contains(&program);
                    child.separator();
                    let action = Action::NeverCompress(program, allowed);
                    child.item(&mut actions, "Compress while minimised", allowed, action);
                }
            }
            menu.submenu(&line, child);
        }
        menu.label(&report::electron_short(scan));
        menu.separator();
    }

    menu.item(&mut actions, "Scan", false, Action::Scan);
    menu.item(&mut actions, "Compress minimised apps now", false, Action::CompressNow);
    let web = Menu::new();
    for app in &apps {
        let running = scan.is_some_and(|s| s.groups.iter().any(|g| app.matches(g)));
        web.submenu(&app.name, app_menu(&mut actions, app, running));
    }
    web.separator();
    web.item(&mut actions, "Add an app…", false, Action::AddApp);
    menu.submenu("Web apps", web);
    menu.item(&mut actions, "Pause", paused, Action::Pause);

    let options = Menu::new();
    let targets = Menu::new();
    let mut choices = vec![60, 65, 70, 75, 80, 85, 90];
    if !choices.contains(&settings.target) {
        choices.push(settings.target);
        choices.sort_unstable();
    }
    for target in choices {
        let chosen = target == settings.target;
        targets.item(&mut actions, &format!("{target}%"), chosen, Action::Target(target));
    }
    options.submenu("RAM target", targets);
    let browsers = Menu::new();
    let chosen = browser::choose(settings).map(|b| b.id);
    let installed = browser::installed();
    for found in &installed {
        let action = Action::Browser(found.id);
        browsers.item(&mut actions, found.id.name(), chosen == Some(found.id), action);
    }
    if installed.is_empty() {
        browsers.label("Chrome or Edge was not found");
    }
    options.submenu("Browser", browsers);
    let compresses = settings.compresses();
    let action = Action::Compress(!compresses);
    options.item(&mut actions, "Compress minimised apps when RAM is high", compresses, action);
    let login = install::starts_at_login();
    options.item(&mut actions, "Start Positron at login", login, Action::StartAtLogin(!login));
    options.separator();
    options.item(&mut actions, "Windows startup apps…", false, Action::StartupApps);
    menu.submenu("Settings", options);
    menu.separator();
    menu.item(&mut actions, "Exit", false, Action::Exit);
    (menu, actions)
}

/// Shows the menu and carries out the choice. Scans first when asked to.
fn show_menu(at: POINT, scan_first: bool) {
    let opened = with(|state| {
        let free = !state.menu_open;
        state.menu_open = true;
        free.then_some((state.window, state.paused))
    });
    let Some(Some((window, paused))) = opened else {
        return;
    };
    if let Ok(settings) = settings::load() {
        with(|state| state.use_settings(settings));
    }
    let (settings, compressed) =
        with(|state| (state.settings.clone(), state.compressed.clone())).unwrap_or_default();
    let compressed = compressed
        .map(|(name, at)| report::compressed_line(&name, now().saturating_sub(at) / 60_000));

    let mut scan_first = scan_first;
    let chosen = loop {
        let scan = if scan_first { scan::run().ok() } else { None };
        let (menu, actions) = build_menu(scan.as_ref(), &settings, paused, compressed.as_deref());
        drop(scan);
        // SAFETY: the window and menu are live. The foreground call and the empty
        // message are what Windows needs to close the menu on an outside click.
        let id = unsafe {
            SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
            let id = TrackPopupMenuEx(menu.handle, flags, at.x, at.y, window, null());
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu.handle);
            id
        };
        let action = usize::try_from(id - 1).ok().and_then(|i| actions.0.get(i).cloned());
        if !matches!(action, Some(Action::Scan)) {
            break action;
        }
        scan_first = true;
    };
    with(|state| state.menu_open = false);
    if let Some(action) = chosen {
        perform(action, window);
    }
}

fn perform(action: Action, window: HWND) {
    match action {
        Action::Scan => {}
        Action::Switch(app) => in_background(move || switch_with_dialogs(&app)),
        Action::Open(app) => in_background(move || {
            open_web(&app);
        }),
        Action::Shortcut(app) => in_background(move || add_shortcut(&app)),
        Action::Compare(app) => run_console(&["compare", &app.id]),
        Action::AddApp => run_console(&["map", "add"]),
        Action::Pause => {
            with(|state| state.set_paused(!state.paused));
        }
        Action::CompressNow => run_console(&["compress"]),
        Action::Compress(on) => save(|s| s.compress = Some(on)),
        Action::NeverCompress(program, never) => {
            save(|s| s.set_never_compress(&program, never));
            let saved = with(|state| state.settings.never_compress.contains(&program));
            if saved == Some(!never) {
                tell("The app was not added", "The list of apps to leave alone is full.");
            }
        }
        Action::Target(target) => save(|s| s.target = target),
        Action::Browser(id) => save(|s| s.browser = Some(id)),
        Action::StartAtLogin(on) => {
            let result = std::env::current_exe()
                .and_then(|exe| install::set_start_at_login(&exe.to_string_lossy(), on));
            if let Err(e) = result {
                tell("The login setting was not changed", &e.to_string());
            }
        }
        Action::StartupApps => {
            switch::open_startup_settings();
        }
        Action::Exit => {
            // SAFETY: the window belongs to this thread.
            unsafe { DestroyWindow(window) };
        }
    }
}

fn save(change: impl FnOnce(&mut Settings)) {
    match settings::update(change) {
        Ok(settings) => {
            with(|state| state.use_settings(settings));
        }
        Err(e) => tell("The setting was not saved", &e.to_string()),
    }
}

/// Runs one task with dialogs at a time, so the tray stays responsive.
fn in_background(task: impl FnOnce() + Send + 'static) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
        let _com = Com::new();
        task();
        BUSY.store(false, Ordering::Release);
    });
    if started.is_err() {
        BUSY.store(false, Ordering::Release);
    }
}

/// Opens a command that asks questions in its own console window.
fn run_console(args: &[&str]) {
    let result = std::env::current_exe().and_then(|exe| {
        Command::new(exe.with_file_name(install::CLI_EXE))
            .args(args)
            .arg("--pause")
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
    });
    if let Err(e) = result {
        tell("The command line tool did not start", &e.to_string());
    }
}

fn open_web(app: &WebApp) -> bool {
    let settings = settings::load().unwrap_or_default();
    let Some(browser) = browser::choose(&settings) else {
        tell("No supported browser was found", "Positron works with Chrome and Edge.");
        return false;
    };
    match browser::open(&browser, &app.url) {
        Ok(()) => true,
        Err(e) => {
            tell(&format!("{} did not start", browser.id.name()), &e.to_string());
            false
        }
    }
}

fn add_shortcut(app: &WebApp) {
    let settings = settings::load().unwrap_or_default();
    let Some(browser) = browser::choose(&settings) else {
        tell("No supported browser was found", "Positron works with Chrome and Edge.");
        return;
    };
    match shortcut::create(app, &browser) {
        Ok(path) => {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            tell(
                "Shortcut added to the Start menu",
                &format!(
                    "\"{name}\" opens {} in {}. It works even when Positron is closed.\n\n{}",
                    app.url.host(),
                    browser.id.name(),
                    app.caution
                ),
            );
        }
        Err(e) => tell("The shortcut was not added", &e.to_string()),
    }
}

const YES: i32 = 101;
const STARTUP: i32 = 102;
const AGAIN: i32 = 103;

struct DialogSteps<'a>(&'a WebApp);

impl Steps for DialogSteps<'_> {
    fn open_web(&mut self) -> bool {
        open_web(self.0)
    }

    fn web_version_works(&mut self) -> bool {
        let dialog = Dialog {
            heading: &format!("Does {} work for you in the browser?", self.0.name),
            text: &format!(
                "Sign in there and check that everything you need works. {}\n\nThe desktop app \
                 stays open until you agree to close it.",
                self.0.caution
            ),
            buttons: &[(YES, "It works, continue"), (CANCEL, "Keep the desktop app")],
            checkbox: None,
        };
        dialog.show().0 == YES
    }

    fn agrees_to_close(&mut self, target: &Target) -> bool {
        let dialog = Dialog {
            heading: &format!("Close the {} desktop app?", self.0.name),
            text: &target.question(),
            buttons: &[(YES, "Close it"), (CANCEL, "Keep it open")],
            checkbox: None,
        };
        dialog.show().0 == YES
    }

    fn look_again(&mut self, outcome: &Outcome) -> bool {
        let name = &self.0.name;
        let done = *outcome == Outcome::Exited;
        let state = if done { "has closed" } else { "is still running" };
        let text = format!(
            "{}\n\nIf {name} starts when you log in, you can turn that off in Windows startup apps.",
            switch::describe(name, outcome)
        );
        let all = [(AGAIN, "Look again"), (STARTUP, "Windows startup apps"), (CANCEL, "Close")];
        let dialog = Dialog {
            heading: &format!("{name} {state}"),
            text: &text,
            buttons: if done { &all[1..] } else { &all },
            checkbox: None,
        };
        match dialog.show().0 {
            AGAIN => true,
            STARTUP => {
                switch::open_startup_settings();
                false
            }
            _ => false,
        }
    }
}

fn switch_with_dialogs(app: &WebApp) {
    let name = &app.name;
    match switch::guided(app, &mut DialogSteps(app), PATIENCE) {
        Ok(End::DesktopNotRunning) => {
            tell(&format!("The {name} desktop app is not running"), "There is nothing to close.")
        }
        Ok(End::NotClosed(reason)) => {
            tell(&format!("{name} was not closed"), &reason.to_string());
        }
        Ok(End::WebNotOpened | End::Declined | End::Finished(_)) => {}
        Err(e) => tell(&format!("{name} was not closed"), &e.to_string()),
    }
}

fn cursor() -> POINT {
    let mut point = POINT::default();
    // SAFETY: `point` is a live output.
    unsafe { GetCursorPos(&mut point) };
    point
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => on_timer(),
        MSG_ICON => {
            // Version 4 messages carry the position in wparam as signed 16-bit pairs.
            let at = POINT {
                x: i32::from(wparam as u16 as i16),
                y: i32::from((wparam >> 16) as u16 as i16),
            };
            match lparam as u32 & 0xffff {
                NIN_SELECT | NIN_KEYSELECT => show_menu(at, true),
                WM_CONTEXTMENU => show_menu(at, false),
                NIN_BALLOONUSERCLICK => show_menu(cursor(), true),
                WM_MOUSEMOVE => {
                    with(State::refresh_tip);
                }
                _ => {}
            }
        }
        MSG_SHOW => show_menu(cursor(), true),
        MSG_SETTINGS => {
            if let Ok(settings) = settings::load() {
                with(|state| state.use_settings(settings));
            }
        }
        WM_POWERBROADCAST => {
            if matches!(wparam as u32, PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC) {
                with(|state| {
                    state.watch.reset();
                    state.idle.reset();
                    cancel_round();
                });
            }
            return 1;
        }
        WM_DESTROY => {
            // SAFETY: removes our own icon and ends our own message loop.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                PostQuitMessage(0);
            }
        }
        _ => {
            if with(|state| message == state.taskbar_created) == Some(true) {
                // Explorer restarted and forgot every icon.
                with(|state| state.add_icon());
                return 0;
            }
            // SAFETY: passes the message on unchanged.
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        }
    }
    0
}

/// Runs the tray app until the user exits. `quiet` is set when Windows starts it
/// at login.
pub fn run(quiet: bool) -> io::Result<()> {
    let class = wide(TRAY_CLASS);
    let mutex = wide("Local\\PositronRamTray");
    // SAFETY: names are null-terminated and live; the mutex is kept until exit;
    // the class and window belong to this thread.
    let window = unsafe {
        let held = CreateMutexW(null(), 0, mutex.as_ptr());
        if !held.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let running = FindWindowW(class.as_ptr(), null());
            if !running.is_null() && !quiet {
                PostMessageW(running, MSG_SHOW, 0, 0);
            }
            return Ok(());
        }
        let instance = GetModuleHandleW(null());
        let definition = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&definition) == 0 {
            return Err(io::Error::last_os_error());
        }
        // A normal, never shown window: message-only windows do not receive
        // power events or Explorer's restart message.
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        window
    };

    let settings = settings::load().unwrap_or_default();
    let taskbar = wide("TaskbarCreated");
    let state = State {
        window,
        // SAFETY: the name is null-terminated.
        taskbar_created: unsafe { RegisterWindowMessageW(taskbar.as_ptr()) },
        icons: [ICON_NORMAL, ICON_HIGH].map(|id| load_icon(id, SM_CXSMICON)),
        large_icon: None,
        tip_updated: 0,
        high: false,
        paused: false,
        menu_open: false,
        watch: Watch::new(settings.target),
        idle: Idle::default(),
        compressing: false,
        next_round: 0,
        compressed: None,
        settings,
    };
    state.add_icon();
    state.start_timer();
    STATE.with(|slot| *slot.borrow_mut() = Some(state));
    on_timer();
    if !quiet {
        notify("Positron is watching RAM", "Click its icon near the clock to scan.");
    }

    let mut message = MSG::default();
    // SAFETY: `message` is live; the loop ends on WM_QUIT (0) or an error (-1).
    unsafe {
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_buffers_never_overflow_or_split_a_character() {
        let mut buffer = [7u16; 8];
        fill(&mut buffer, "abc");
        assert_eq!(buffer, [97, 98, 99, 0, 0, 0, 0, 0]);
        fill(&mut buffer, "0123456789");
        assert_eq!(buffer[7], 0);
        fill(&mut buffer, "012345😀");
        assert_eq!(buffer, [48, 49, 50, 51, 52, 53, 0, 0]);
    }
}
