//! Asks a desktop app to close, the same way its own close button does.
//!
//! Positron never ends or suspends a process. It holds a handle to every
//! process it is about to address, and Windows does not reuse a PID while a
//! handle to it is open, so a request cannot reach a stranger.

use std::io;
use std::os::windows::io::OwnedHandle;
use std::time::{Duration, Instant};

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, GWL_EXSTYLE, GW_OWNER, SW_SHOWNORMAL, WM_CLOSE,
    WS_EX_TOOLWINDOW,
};

use crate::apps::WebApp;
use crate::group::{index_by_pid, parent_index, started_by, Group};
use crate::process::{self, Process};
use crate::scan;
use crate::win::{from_wide, open_process, raw, sanitize, wide};

/// How long to wait for an app to end before reporting what is left.
pub const PATIENCE: Duration = Duration::from_secs(10);

pub struct Member {
    pub pid: u32,
    pub name: String,
    handle: OwnedHandle,
}

impl Member {
    fn is_running(&self) -> bool {
        // SAFETY: the handle is open and has the synchronize right.
        unsafe { WaitForSingleObject(raw(&self.handle), 0) == WAIT_TIMEOUT }
    }
}

pub struct Window {
    handle: HWND,
    pid: u32,
    pub title: String,
}

/// A running desktop app, pinned by process handles.
pub struct Target {
    pub name: String,
    pub instances: usize,
    pub members: Vec<Member>,
    pub windows: Vec<Window>,
    /// Programs started from the app that may end with it.
    pub started: Vec<String>,
    /// Positron itself was started from this app.
    pub hosts_positron: bool,
    /// Windows denied access to part of the app, which normally means it runs
    /// as administrator.
    pub denied: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every process of the app has ended.
    Exited,
    /// A window is still open, perhaps with a question about unsaved work.
    WindowOpen(Vec<String>),
    /// No window is left, but processes remain, usually in the notification area.
    InBackground(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub enum CloseError {
    HostsPositron,
    NoWindow,
    /// The window or its process changed after the user confirmed.
    Changed,
    /// The app runs as administrator, and Windows blocks the request.
    Elevated,
}

impl std::fmt::Display for CloseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::HostsPositron => {
                "Positron was started from inside this app, so closing it would end Positron too."
            }
            Self::NoWindow => "The app has no open window. Quit it from its icon near the clock.",
            Self::Changed => "The app changed after you confirmed, so nothing was closed.",
            Self::Elevated => {
                "The app runs as administrator, so Windows did not allow the request. Close it yourself."
            }
        })
    }
}

/// Every top-level window, seen or not, in front-to-back order.
pub(crate) fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector passed below, alive for the whole enumeration.
        let list = unsafe { &mut *(list as *mut Vec<HWND>) };
        list.push(window);
        1
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call and receives a live vector.
    unsafe { EnumWindows(Some(collect), std::ptr::from_mut(&mut all) as LPARAM) };
    all
}

/// Visible top-level windows without an owner, in front-to-back order.
fn main_windows() -> Vec<(HWND, u32)> {
    top_level_windows().into_iter().filter(|&w| is_main(w)).map(|w| (w, owner_pid(w))).collect()
}

fn is_main(window: HWND) -> bool {
    // SAFETY: these calls accept any window handle, including a stale one.
    unsafe {
        IsWindowVisible(window) != 0
            && GetWindow(window, GW_OWNER).is_null()
            && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
    }
}

pub(crate) fn owner_pid(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is a live output; a stale handle leaves it at zero.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

fn title(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer is live and its length is passed.
    unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    let title = sanitize(&from_wide(&buffer));
    if title.is_empty() {
        "(untitled window)".into()
    } else {
        title
    }
}

fn is_ancestor_of_this_process(processes: &[Process], group: &Group) -> bool {
    let by_pid = index_by_pid(processes);
    // SAFETY: no arguments, cannot fail.
    let mut current = by_pid.get(&unsafe { GetCurrentProcessId() }).copied();
    for _ in 0..64 {
        match current {
            Some(index) if group.members.contains(&index) => return true,
            Some(index) => current = parent_index(processes, &by_pid, index),
            None => return false,
        }
    }
    false
}

/// Finds the app's desktop version if it is running.
pub fn find(app: &WebApp) -> io::Result<Option<Target>> {
    let scan = scan::run()?;
    let Some(group) = scan.groups.iter().find(|g| app.matches(g)) else {
        return Ok(None);
    };
    // Windows components group by bare name; everything else by full path.
    if !group.key.contains('\\') {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "this program is part of Windows, so Positron will not close it",
        ));
    }
    let mut denied = false;
    let members: Vec<Member> = group
        .members
        .iter()
        .filter_map(|&index| {
            let known = &scan.processes[index];
            let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
            let Some(handle) = open_process(known.pid, access) else {
                denied |= access_was_denied();
                return None;
            };
            process::is_same(&handle, known).then(|| Member {
                pid: known.pid,
                name: sanitize(&known.name),
                handle,
            })
        })
        .collect();
    let windows = main_windows()
        .into_iter()
        .filter(|(_, pid)| members.iter().any(|m| m.pid == *pid))
        .map(|(handle, pid)| Window { handle, pid, title: title(handle) })
        .collect();
    let mut started: Vec<String> = started_by(&scan.processes, group)
        .into_iter()
        .filter(|p| !p.name.eq_ignore_ascii_case("conhost.exe"))
        .map(|p| sanitize(&p.name))
        .collect();
    started.sort_unstable();
    started.dedup();
    Ok(Some(Target {
        name: app.name.clone(),
        instances: group.instances,
        hosts_positron: is_ancestor_of_this_process(&scan.processes, group),
        members,
        windows,
        started,
        denied,
    }))
}

fn access_was_denied() -> bool {
    io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
}

impl Target {
    /// What the user is asked to agree to.
    pub fn question(&self) -> String {
        let mut text = format!("Positron will ask {} to close:\n", self.name);
        for window in self.windows.iter().take(8) {
            text += &format!("  • {}\n", window.title);
        }
        if self.windows.len() > 8 {
            text += &format!("  • and {} more\n", self.windows.len() - 8);
        }
        text += "\nIf it asks about unsaved work, answer in the app. Positron never forces it.";
        if !self.started.is_empty() {
            let shown: Vec<&str> = self.started.iter().take(8).map(String::as_str).collect();
            text += &format!(
                "\n\nThese programs were started from it and may end too: {}.",
                shown.join(", ")
            );
        }
        text
    }

    /// Posts a normal close request to the windows the user was shown.
    /// Call only after an explicit confirmation.
    pub fn request_close(&self) -> Result<usize, CloseError> {
        if self.hosts_positron {
            return Err(CloseError::HostsPositron);
        }
        if self.denied {
            return Err(CloseError::Elevated);
        }
        if self.windows.is_empty() {
            return Err(CloseError::NoWindow);
        }
        let mut sent = 0;
        for window in &self.windows {
            let owner = self.members.iter().find(|m| m.pid == window.pid);
            let same = owner.is_some_and(Member::is_running)
                && owner_pid(window.handle) == window.pid
                && is_main(window.handle);
            if !same {
                continue;
            }
            // SAFETY: a posted message has no pointers; the handle was just checked.
            if unsafe { PostMessageW(window.handle, WM_CLOSE, 0, 0) } != 0 {
                sent += 1;
            } else if access_was_denied() {
                return Err(CloseError::Elevated);
            }
        }
        if sent == 0 {
            return Err(CloseError::Changed);
        }
        Ok(sent)
    }

    /// Waits for the app to end, then reports what is left.
    pub fn wait(&self, limit: Duration) -> Outcome {
        let deadline = Instant::now() + limit;
        loop {
            let running = self.members.iter().filter(|m| m.is_running()).count();
            if running == 0 {
                return Outcome::Exited;
            }
            if Instant::now() >= deadline {
                // Look again rather than trust the old list: a prompt or a new
                // window may have appeared since.
                let open: Vec<String> = main_windows()
                    .into_iter()
                    .filter(|(_, pid)| self.members.iter().any(|m| m.pid == *pid))
                    .map(|(window, _)| title(window))
                    .collect();
                return if open.is_empty() {
                    Outcome::InBackground(running)
                } else {
                    Outcome::WindowOpen(open)
                };
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// The parts of a switch that involve the user or the browser.
pub trait Steps {
    /// Opens the web version. Returns false if that failed.
    fn open_web(&mut self) -> bool;
    /// Asks whether the web version is signed in and does what is needed.
    fn web_version_works(&mut self) -> bool;
    /// Shows what will close and asks for permission. Asked every time.
    fn agrees_to_close(&mut self, target: &Target) -> bool;
    /// Shows the outcome. Returns true to wait and look again.
    fn look_again(&mut self, outcome: &Outcome) -> bool;
}

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    WebNotOpened,
    DesktopNotRunning,
    /// The user kept the desktop app. Nothing was sent to it.
    Declined,
    NotClosed(CloseError),
    Finished(Outcome),
}

/// Opens the web version first, and closes the desktop app only after two
/// separate yeses. Every other answer leaves it running.
pub fn guided(app: &WebApp, steps: &mut dyn Steps, patience: Duration) -> io::Result<End> {
    if !steps.open_web() {
        return Ok(End::WebNotOpened);
    }
    // Look only now, and again after each question: minutes may pass in between.
    if find(app)?.is_none() {
        return Ok(End::DesktopNotRunning);
    }
    if !steps.web_version_works() {
        return Ok(End::Declined);
    }
    let Some(target) = find(app)? else {
        return Ok(End::DesktopNotRunning);
    };
    if target.hosts_positron {
        return Ok(End::NotClosed(CloseError::HostsPositron));
    }
    if target.denied {
        return Ok(End::NotClosed(CloseError::Elevated));
    }
    if target.windows.is_empty() {
        return Ok(End::NotClosed(CloseError::NoWindow));
    }
    if !steps.agrees_to_close(&target) {
        return Ok(End::Declined);
    }
    if let Err(reason) = target.request_close() {
        return Ok(End::NotClosed(reason));
    }
    loop {
        let mut outcome = target.wait(patience);
        if outcome == Outcome::Exited {
            // An updater or a second copy may have started it again.
            if let Some(rest) = find(app)? {
                outcome = Outcome::InBackground(rest.members.len());
            }
        }
        if !steps.look_again(&outcome) || outcome == Outcome::Exited {
            return Ok(End::Finished(outcome));
        }
    }
}

/// Explains an outcome and what to do next.
pub fn describe(name: &str, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Exited => format!("{name} has closed completely."),
        Outcome::WindowOpen(titles) => format!(
            "{name} is still open ({}). It may be asking about unsaved work. Answer in the app; \
             Positron will not force it.",
            titles.join(", ")
        ),
        Outcome::InBackground(count) => format!(
            "{name} closed its window but {count} process{} still running, so its RAM is still in \
             use. To quit it, right-click its icon near the clock and choose Quit or Exit. Its \
             own settings may have an option to stop running in the background.",
            if *count == 1 { " is" } else { "es are" }
        ),
    }
}

/// Opens the Windows page where the user can stop an app from starting at login.
pub fn open_startup_settings() -> bool {
    let (verb, page) = (wide("open"), wide("ms-settings:startupapps"));
    let null = std::ptr::null();
    let _com = crate::com::Com::new();
    // SAFETY: both strings are fixed, null-terminated and live during the call.
    let result = unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), page.as_ptr(), null, null, SW_SHOWNORMAL)
    };
    result as usize > 32
}
