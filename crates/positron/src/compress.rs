//! Compresses the memory of Electron apps that are minimised or hidden.
//!
//! `EmptyWorkingSet` tells Windows that a process does not need its pages at
//! the moment. Windows then compresses the private ones, still in RAM, and
//! hands each one back when the app touches it. The app is not closed,
//! suspended, limited or changed, and nothing inside it is read.

use std::io;
use std::mem::size_of;
use std::os::windows::io::OwnedHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FILETIME, HWND, RECT};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Threading::{
    GetSystemTimes, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowRect, IsIconic, IsWindowVisible,
};

use crate::audio;
use crate::evidence::file_name;
use crate::group::Group;
use crate::process;
use crate::scan::{self, Scan};
use crate::settings::Settings;
use crate::switch::{owner_pid, top_level_windows};
use crate::win::{open_process, raw};

/// The least that `EmptyWorkingSet` accepts. These rights cannot read or write
/// a process's memory, end it or start anything in it.
const RIGHTS: PROCESS_ACCESS_RIGHTS = LOOK | PROCESS_SET_QUOTA;
const LOOK: PROCESS_ACCESS_RIGHTS = PROCESS_QUERY_LIMITED_INFORMATION;

/// Below this, the work is not worth what it gives back.
const WORTH_IT: u64 = 100 << 20;
/// How long to watch processor use before touching an app.
const LISTEN: Duration = Duration::from_secs(10);
/// Percent of one processor. An app above it is doing something.
const APP_BUSY: f64 = 3.0;
/// Percent of all processors. Above it, the PC has better things to do.
const PC_BUSY: f64 = 50.0;

/// Why an app was left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Excluded,
    Open,
    /// No sign of its windows, for example because Positron was started in
    /// another Windows session.
    Unseen,
    Sound,
    SoundUnknown,
    Small,
    Busy,
    /// Usually an app that runs as administrator.
    Denied,
}

impl Skip {
    /// Whether asking again before the app is next used could change the answer.
    fn may_change(self) -> bool {
        matches!(self, Self::Open | Self::Unseen | Self::Sound | Self::SoundUnknown | Self::Busy)
    }
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Excluded => "left alone, because you turned this off for it",
            Self::Open => "left alone, because one of its windows is open",
            Self::Unseen => "left alone, because Positron cannot see its windows from here",
            Self::Sound => "left alone, because it is playing or recording sound",
            Self::SoundUnknown => {
                "left alone, because Windows did not say whether it is using sound"
            }
            Self::Small => "left alone, because it uses little RAM",
            Self::Busy => "left alone, because it is busy",
            Self::Denied => "Windows did not allow it. The app may run as administrator",
        })
    }
}

/// What is known about an app at the moment of the decision. `None` means that
/// Windows did not say, and then the app is left alone.
#[derive(Clone, Copy, Debug)]
struct Facts {
    excluded: bool,
    open: Option<bool>,
    sound: Option<bool>,
    private_ws: u64,
    /// Percent of one processor.
    cpu: f64,
}

impl Facts {
    /// `asked` is true when the user wants it now. That overrules the limits
    /// that only save effort, never the ones that protect what the user is doing.
    fn verdict(&self, asked: bool) -> Result<(), Skip> {
        if self.excluded {
            Err(Skip::Excluded)
        } else if self.open != Some(false) {
            Err(if self.open.is_none() { Skip::Unseen } else { Skip::Open })
        } else if self.sound != Some(false) {
            Err(if self.sound.is_none() { Skip::SoundUnknown } else { Skip::Sound })
        } else if !asked && self.private_ws < WORTH_IT {
            Err(Skip::Small)
        } else if !asked && self.cpu > APP_BUSY {
            Err(Skip::Busy)
        } else {
            Ok(())
        }
    }
}

/// An app whose memory was compressed. The sizes are its private working set.
/// The difference is not RAM saved: Windows keeps a compressed copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compressed {
    pub name: String,
    pub processes: usize,
    pub before: u64,
    pub after: u64,
}

/// The processes that own windows, split by whether the user can see them.
struct View {
    open: Vec<u32>,
    /// Chromium-based processes with windows, all of them out of sight.
    away: Vec<u32>,
}

fn is_chromium_window(window: HWND) -> bool {
    const PREFIX: &str = "Chrome_WidgetWin_";
    let mut class = [0u16; PREFIX.len() + 1];
    // SAFETY: the buffer is live and its length, with the terminator, is passed.
    // A longer class name is cut, which leaves the part that matters.
    unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    class.iter().zip(PREFIX.encode_utf16()).all(|(a, b)| *a == b)
}

fn look() -> View {
    let (mut open, mut away) = (Vec::new(), Vec::new());
    for window in top_level_windows() {
        let mut area = RECT::default();
        // SAFETY: these calls accept any window handle, including a stale one,
        // and `area` is a live output.
        let (sized, seen) = unsafe {
            GetWindowRect(window, &mut area);
            let sized = area.right > area.left && area.bottom > area.top;
            (sized, IsWindowVisible(window) != 0 && IsIconic(window) == 0)
        };
        // Helpers such as the GPU process own empty windows that say nothing.
        if sized && seen {
            open.push(owner_pid(window));
        } else if sized && is_chromium_window(window) {
            away.push(owner_pid(window));
        }
    }
    away.sort_unstable();
    away.dedup();
    away.retain(|pid| !open.contains(pid));
    View { open, away }
}

/// Chromium-based processes that own windows, none of which the user can see.
pub fn out_of_sight() -> Vec<u32> {
    look().away
}

pub fn on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a live output.
    unsafe { GetSystemPowerStatus(&mut status) != 0 && status.ACLineStatus == 0 }
}

/// Without this Windows component the memory would go to the disk instead,
/// which is slow to come back. Windows Server leaves it off.
fn windows_compresses(scan: &Scan) -> bool {
    scan.groups.iter().any(|g| g.key == scan::COMPRESSION)
}

/// Windows components group by bare name and are never touched.
fn is_electron_app(group: &Group) -> bool {
    group.verdict.kind.is_electron() && group.key.contains('\\')
}

/// The program that identifies an app in the settings.
pub fn program(group: &Group) -> String {
    file_name(&group.key).to_string()
}

/// An app with a handle to each of its processes, so that nothing can take
/// their place between the decision and the call.
struct Pinned<'a> {
    group: &'a Group,
    pids: Vec<u32>,
    members: Vec<OwnedHandle>,
}

impl<'a> Pinned<'a> {
    fn new(scan: &Scan, group: &'a Group) -> Self {
        let known = || group.members.iter().map(|&index| &scan.processes[index]);
        let members = known()
            .filter_map(|p| {
                open_process(p.pid, RIGHTS).filter(|handle| process::is_same(handle, p))
            })
            .collect();
        Self { group, pids: known().map(|p| p.pid).collect(), members }
    }

    fn private_ws(&self) -> u64 {
        self.members.iter().filter_map(|m| process::counters(m).0).sum()
    }

    /// Processor time so far, in 100 ns units.
    fn cpu(&self) -> u64 {
        self.members.iter().filter_map(process::times).map(|(_, cpu)| cpu).sum()
    }

    /// Every Chromium-based app owns windows, even when it shows none. Finding
    /// none at all means looking in the wrong place, not that it is hidden.
    fn is_open(&self) -> Option<bool> {
        let view = look();
        let has = |list: &[u32]| self.pids.iter().any(|pid| list.contains(pid));
        (has(&view.open) || has(&view.away)).then(|| has(&view.open))
    }

    /// Compares the program too, because the app may have started the process
    /// that plays only a moment ago.
    fn uses_sound(&self, active: &[u32]) -> bool {
        active.iter().any(|&pid| {
            let path = || process::image_path(&open_process(pid, LOOK)?);
            self.pids.contains(&pid) || (self.group.path.is_some() && path() == self.group.path)
        })
    }

    fn facts(&self, settings: &Settings, sound: &io::Result<Vec<u32>>, cpu: f64) -> Facts {
        Facts {
            excluded: settings.never_compress.contains(&program(self.group)),
            open: self.is_open(),
            sound: sound.as_ref().ok().map(|active| self.uses_sound(active)),
            private_ws: self.private_ws(),
            cpu,
        }
    }

    fn compress(&self) -> Result<Compressed, Skip> {
        let before = self.private_ws();
        let done = self.members.iter().filter(|member| {
            // SAFETY: the handle is open and has both rights the call needs.
            unsafe { K32EmptyWorkingSet(raw(member)) != 0 }
        });
        let processes = done.count();
        if processes == 0 {
            return Err(Skip::Denied);
        }
        Ok(Compressed {
            name: self.group.name.clone(),
            processes,
            before,
            after: self.private_ws(),
        })
    }
}

/// An app the user asked about, by name, and what happened to it.
pub type Answer = (String, Result<Compressed, Skip>);

/// Compresses every Electron app that is out of sight, or only `program`,
/// because the user asked for it now.
pub fn now(settings: &Settings, only: Option<&str>) -> io::Result<Vec<Answer>> {
    let scan = scan::run()?;
    if !windows_compresses(&scan) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows memory compression is off on this PC, so this would only move memory to the disk",
        ));
    }
    Ok(answer(&scan, settings, only))
}

/// The part of [`now`] that does not depend on how the PC is set up.
pub fn answer(scan: &Scan, settings: &Settings, only: Option<&str>) -> Vec<Answer> {
    let sound = audio::active();
    scan.groups
        .iter()
        .filter(|g| is_electron_app(g))
        .filter(|g| only.is_none_or(|name| program(g).eq_ignore_ascii_case(name)))
        .map(|group| {
            let app = Pinned::new(scan, group);
            let verdict = app.facts(settings, &sound, 0.0).verdict(true);
            (group.name.clone(), verdict.and_then(|()| app.compress()))
        })
        .collect()
}

/// What one automatic round decided. A due process that is in neither list
/// keeps its turn.
#[derive(Debug, Default)]
pub struct Round {
    /// Needs nothing more until the app has been used again.
    pub settled: Vec<u32>,
    /// Was in use in some other way.
    pub postponed: Vec<u32>,
    pub compressed: Option<Compressed>,
}

/// Compresses at most one app, the largest that is ready, so that the work is
/// spread out and RAM can be read again before the next one. Takes about ten
/// seconds, nearly all of it asleep. Needs COM on this thread.
///
/// `waiting` are processes that have not been out of sight for long enough, so
/// an app that has one is not ready either. `wanted` turns false when the user
/// pauses Positron or changes their mind meanwhile.
pub fn round(
    due: &[u32],
    waiting: &[u32],
    settings: &Settings,
    wanted: impl Fn() -> bool,
) -> Round {
    let mut round = Round::default();
    let scan = match scan::run() {
        Ok(scan) if windows_compresses(&scan) => scan,
        Ok(_) => return Round { settled: due.to_vec(), ..round },
        Err(_) => return Round { postponed: due.to_vec(), ..round },
    };
    // Largest first, because the scan sorts them.
    let mut apps: Vec<(Pinned, u64)> = Vec::new();
    for group in scan.groups.iter().filter(|g| is_electron_app(g)) {
        let has = |list: &[u32]| {
            group.members.iter().any(|&index| list.contains(&scan.processes[index].pid))
        };
        if has(due) {
            let app = Pinned::new(&scan, group);
            if has(waiting) {
                round.postponed.extend(due.iter().filter(|pid| app.pids.contains(pid)));
                continue;
            }
            let cpu = app.cpu();
            apps.push((app, cpu));
        }
    }
    let known = |pid: &u32| apps.iter().any(|(app, _)| app.pids.contains(pid));
    round.settled =
        due.iter().copied().filter(|pid| !known(pid) && !round.postponed.contains(pid)).collect();
    if apps.is_empty() {
        return round;
    }

    let (pc, start) = (pc_times(), Instant::now());
    std::thread::sleep(LISTEN);
    let elapsed = start.elapsed().as_secs_f64();
    let quiet = pc_use(pc, pc_times()) <= PC_BUSY;
    let sound = audio::active();
    // Nothing may come between this question and the work, which is short.
    if !quiet || !wanted() {
        round.postponed.extend(due.iter().filter(|pid| known(pid)));
        return round;
    }
    for (app, cpu) in &apps {
        let cpu = app.cpu().saturating_sub(*cpu) as f64 / 1e7 / elapsed * 100.0;
        let verdict = app.facts(settings, &sound, cpu).verdict(false);
        let result = verdict.and_then(|()| app.compress());
        let mine = due.iter().copied().filter(|pid| app.pids.contains(pid));
        match result {
            Err(reason) if reason.may_change() => round.postponed.extend(mine),
            Err(_) => round.settled.extend(mine),
            Ok(done) => {
                round.settled.extend(mine);
                round.compressed = Some(done);
                break;
            }
        }
    }
    round
}

/// Idle and total processor time of the PC, in 100 ns units.
fn pc_times() -> Option<(u64, u64)> {
    const _: () = assert!(size_of::<FILETIME>() == 8);
    let mut t = [FILETIME::default(); 3];
    let [idle, kernel, user] = &mut t;
    // SAFETY: all three outputs are live.
    let ok = unsafe { GetSystemTimes(idle, kernel, user) } != 0;
    // Windows counts idle time as kernel time as well.
    ok.then(|| (process::ticks(t[0]), process::ticks(t[1]) + process::ticks(t[2])))
}

/// Percent of all processors in use between two readings. Without a reading,
/// assumes the worst.
fn pc_use(before: Option<(u64, u64)>, after: Option<(u64, u64)>) -> f64 {
    match (before, after) {
        (Some(a), Some(b)) if b.1 > a.1 => {
            100.0 * (1.0 - b.0.saturating_sub(a.0) as f64 / (b.1 - a.1) as f64)
        }
        _ => 100.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY: Facts = Facts {
        excluded: false,
        open: Some(false),
        sound: Some(false),
        private_ws: 800 << 20,
        cpu: 0.5,
    };

    #[test]
    fn compresses_a_large_quiet_app_that_is_out_of_sight() {
        assert_eq!(READY.verdict(false), Ok(()));
        assert_eq!(READY.verdict(true), Ok(()));
    }

    #[test]
    fn nothing_overrules_what_the_user_is_doing() {
        for asked in [false, true] {
            assert_eq!(Facts { excluded: true, ..READY }.verdict(asked), Err(Skip::Excluded));
            assert_eq!(Facts { open: Some(true), ..READY }.verdict(asked), Err(Skip::Open));
            assert_eq!(Facts { sound: Some(true), ..READY }.verdict(asked), Err(Skip::Sound));
        }
    }

    #[test]
    fn an_app_is_left_alone_when_windows_does_not_say_what_it_is_doing() {
        for asked in [false, true] {
            assert_eq!(Facts { open: None, ..READY }.verdict(asked), Err(Skip::Unseen));
            assert_eq!(Facts { sound: None, ..READY }.verdict(asked), Err(Skip::SoundUnknown));
        }
    }

    #[test]
    fn small_and_busy_apps_are_left_alone_unless_the_user_asks() {
        let small = Facts { private_ws: 60 << 20, ..READY };
        let busy = Facts { cpu: 20.0, ..READY };
        assert_eq!((small.verdict(false), small.verdict(true)), (Err(Skip::Small), Ok(())));
        assert_eq!((busy.verdict(false), busy.verdict(true)), (Err(Skip::Busy), Ok(())));
    }

    #[test]
    fn only_passing_reasons_earn_another_look() {
        let passing = [Skip::Open, Skip::Unseen, Skip::Sound, Skip::SoundUnknown, Skip::Busy];
        assert!(passing.iter().all(|s| s.may_change()));
        assert!([Skip::Excluded, Skip::Small, Skip::Denied].iter().all(|s| !s.may_change()));
    }

    #[test]
    fn processor_use_is_the_part_that_was_not_idle() {
        assert_eq!(pc_use(Some((100, 1000)), Some((850, 2000))), 25.0);
        assert_eq!(pc_use(Some((0, 1000)), Some((1000, 2000))), 0.0);
        assert_eq!(pc_use(None, Some((1, 2))), 100.0);
        assert_eq!(pc_use(Some((5, 5)), Some((5, 5))), 100.0);
        let (idle, total) = pc_times().unwrap();
        assert!(idle > 0 && idle < total);
    }

    #[test]
    fn a_process_is_never_both_in_and_out_of_sight() {
        let view = look();
        assert!(view.away.iter().all(|pid| !view.open.contains(pid)));
    }

    #[test]
    fn rounds_about_processes_that_are_not_electron_apps_do_nothing() {
        let own = std::process::id();
        let round = round(&[own, u32::MAX], &[], &Settings::default(), || true);
        assert_eq!((round.settled, round.postponed), (vec![own, u32::MAX], vec![]));
        assert!(round.compressed.is_none());
    }
}
