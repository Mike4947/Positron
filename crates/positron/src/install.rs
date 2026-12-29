//! Per-user installation. Nothing here needs administrator rights.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, PostMessageW, SendMessageTimeoutW, HWND_BROADCAST,
    SMTO_ABORTIFHUNG, WM_CLOSE, WM_SETTINGCHANGE,
};

use crate::settings;
use crate::shortcut::{self, Removed};
use crate::tray::TRAY_CLASS;
use crate::win::{
    open_process, raw, reg_delete_key, reg_delete_value, reg_set_dword, reg_set_string,
    reg_set_text, reg_string, reg_string_unexpanded, wide, Root, REG_EXPAND_SZ,
};

pub const CLI_EXE: &str = "positron.exe";
pub const TRAY_EXE: &str = "positron-tray.exe";

/// Posit's data science IDE is also called Positron and may be installed in
/// `Programs\Positron`, so this app keeps to its own folder and identifiers.
const FOLDER: &str = "Positron RAM";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PositronRAM";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "PositronRAM";
const ENVIRONMENT_KEY: &str = "Environment";
const MENU_LINK: &str = "Positron.lnk";

pub fn default_dir() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| Path::new(&base).join("Programs").join(FOLDER))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Choices {
    /// `None` keeps the current setting, which is off for a new installation.
    pub start_at_login: Option<bool>,
}

pub fn installed_version() -> Option<String> {
    reg_string(Root::User, UNINSTALL_KEY, "DisplayVersion")
}

/// Compares `major.minor.patch`. Unreadable parts count as zero.
pub fn is_newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| {
        let mut n = v.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        [n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0)]
    };
    parts(a) > parts(b)
}

/// Asks a running tray app from `dir` to exit and waits for it. Returns whether
/// one was running.
pub fn stop_tray(dir: &Path) -> io::Result<bool> {
    let mut stopped = false;
    let class = wide(TRAY_CLASS);
    let mut previous: HWND = std::ptr::null_mut();
    // A few users might run several sessions; the cap only guards the loop.
    for _ in 0..16 {
        let mut pid = 0;
        // SAFETY: the class name is null-terminated; stale handles are tolerated.
        unsafe {
            previous =
                FindWindowExW(std::ptr::null_mut(), previous, class.as_ptr(), std::ptr::null());
            if previous.is_null() {
                return Ok(stopped);
            }
            GetWindowThreadProcessId(previous, &mut pid);
        }
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let Some(process) = open_process(pid, access) else {
            continue;
        };
        let ours = crate::process::image_path(&process)
            .is_some_and(|p| Path::new(&p) == dir.join(TRAY_EXE));
        if !ours {
            continue;
        }
        // SAFETY: posts a message without pointers and waits on an open handle.
        let ended = unsafe {
            PostMessageW(previous, WM_CLOSE, 0, 0);
            WaitForSingleObject(raw(&process), 10_000) == WAIT_OBJECT_0
        };
        if !ended {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Positron is still running. Choose Exit from its icon near the clock and try again.",
            ));
        }
        stopped = true;
        previous = std::ptr::null_mut();
    }
    Ok(stopped)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().into();
    name.push(suffix);
    name.into()
}

/// Replaces all files or none. A running program can be renamed but not
/// overwritten, so old versions are moved aside first.
fn replace_files(dir: &Path, files: &[(&'static str, &[u8])]) -> io::Result<()> {
    for (name, bytes) in files {
        fs::write(sibling(&dir.join(name), ".new"), bytes)?;
    }
    let mut done: Vec<&str> = Vec::new();
    let mut swap = |name: &'static str| -> io::Result<()> {
        let path = dir.join(name);
        let old = sibling(&path, ".old");
        let _ = fs::remove_file(&old);
        if path.exists() {
            fs::rename(&path, &old)?;
        }
        done.push(name);
        fs::rename(sibling(&path, ".new"), &path)
    };
    let result = files.iter().try_for_each(|&(name, _)| swap(name));
    for name in &done {
        let path = dir.join(name);
        let old = sibling(&path, ".old");
        if result.is_err() && old.exists() {
            let _ = fs::remove_file(&path);
            let _ = fs::rename(&old, &path);
        } else {
            // Fails while an old command-line run is active; the next install
            // or the uninstaller removes it.
            let _ = fs::remove_file(&old);
        }
    }
    for (name, _) in files {
        let _ = fs::remove_file(sibling(&dir.join(name), ".new"));
    }
    result
}

/// Installs or upgrades. Settings live elsewhere and are not touched. Returns
/// whether the tray app was running before.
pub fn install(dir: &Path, cli: &[u8], tray: &[u8], choices: Choices) -> io::Result<bool> {
    fs::create_dir_all(dir)?;
    let was_running = stop_tray(dir)?;
    replace_files(dir, &[(CLI_EXE, cli), (TRAY_EXE, tray)])?;

    let tray_path = dir.join(TRAY_EXE).to_string_lossy().into_owned();
    let folder = dir.to_string_lossy().into_owned();
    let menu = shortcut::programs_folder()?.join(MENU_LINK);
    if !menu.exists() || is_our_link(&menu, dir) {
        shortcut::write(&menu, &tray_path, "", "Shows what is using RAM")?;
    }

    let root = Root::User;
    let text = |name: &str, value: &str| reg_set_string(root, UNINSTALL_KEY, name, value);
    text("DisplayName", "Positron")?;
    text("DisplayVersion", crate::VERSION)?;
    text("Publisher", "Positron")?;
    text("DisplayIcon", &tray_path)?;
    text("InstallLocation", &folder)?;
    text("UninstallString", &format!("\"{tray_path}\" --uninstall"))?;
    text("QuietUninstallString", &format!("\"{tray_path}\" --uninstall --silent"))?;
    let kib = ((cli.len() + tray.len()) / 1024) as u32;
    reg_set_dword(root, UNINSTALL_KEY, "EstimatedSize", kib)?;
    reg_set_dword(root, UNINSTALL_KEY, "NoModify", 1)?;
    reg_set_dword(root, UNINSTALL_KEY, "NoRepair", 1)?;

    if let Some(on) = choices.start_at_login {
        set_start_at_login(&tray_path, on)?;
    }
    Ok(was_running)
}

/// Lets the user type `positron` in a new terminal.
pub fn add_to_path(dir: &Path) -> io::Result<()> {
    let folder = dir.to_string_lossy();
    change_path(|path| path_with(path, &folder))
}

pub fn is_on_path(dir: &Path) -> bool {
    let folder = dir.to_string_lossy();
    reg_string_unexpanded(Root::User, ENVIRONMENT_KEY, "Path")
        .ok()
        .flatten()
        .is_some_and(|(path, _)| path_with(&path, &folder).is_none())
}

fn is_our_link(link: &Path, dir: &Path) -> bool {
    shortcut::read(link).is_ok_and(|(target, _)| Path::new(&target) == dir.join(TRAY_EXE))
}

pub fn starts_at_login() -> bool {
    reg_string(Root::User, RUN_KEY, RUN_VALUE).is_some()
}

pub fn set_start_at_login(tray_path: &str, on: bool) -> io::Result<()> {
    if on {
        reg_set_string(Root::User, RUN_KEY, RUN_VALUE, &format!("\"{tray_path}\" --login"))
    } else {
        reg_delete_value(Root::User, RUN_KEY, RUN_VALUE)
    }
}

fn same_folder(entry: &str, folder: &str) -> bool {
    let clean = |s: &str| s.trim().trim_matches('"').trim_end_matches('\\').to_lowercase();
    clean(entry) == clean(folder)
}

/// The new value of `Path`, or `None` when nothing needs to change. A final
/// semicolon stays final, so that `path_without` restores the exact original.
fn path_with(path: &str, folder: &str) -> Option<String> {
    if path.split(';').any(|entry| same_folder(entry, folder)) {
        return None;
    }
    Some(match path {
        "" => folder.to_string(),
        _ if path.ends_with(';') => format!("{path}{folder};"),
        _ => format!("{path};{folder}"),
    })
}

fn path_without(path: &str, folder: &str) -> Option<String> {
    let kept: Vec<&str> = path.split(';').filter(|entry| !same_folder(entry, folder)).collect();
    (kept.len() != path.split(';').count()).then(|| kept.join(";"))
}

/// Edits the user's `Path`, keeping its type and every other entry as it is.
fn change_path(change: impl Fn(&str) -> Option<String>) -> io::Result<()> {
    let stored = reg_string_unexpanded(Root::User, ENVIRONMENT_KEY, "Path")?;
    let (path, kind) = stored.unwrap_or((String::new(), REG_EXPAND_SZ));
    let Some(changed) = change(&path) else {
        return Ok(());
    };
    if changed.is_empty() {
        reg_delete_value(Root::User, ENVIRONMENT_KEY, "Path")?;
    } else {
        reg_set_text(Root::User, ENVIRONMENT_KEY, "Path", &changed, kind)?;
    }
    let name = wide("Environment");
    // SAFETY: the string outlives the call, which returns after two seconds at most
    // for each window that does not answer.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            name.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            2000,
            std::ptr::null_mut(),
        );
    }
    Ok(())
}

/// Removes Positron from `dir`. Returns notes about anything left in place.
/// Deletes only files Positron installed, never a folder's other contents.
pub fn uninstall(dir: &Path, keep_data: bool) -> io::Result<Vec<String>> {
    stop_tray(dir)?;
    let mut notes = Vec::new();
    if !keep_data {
        remove_data(&mut notes);
    }

    set_start_at_login("", false)?;
    let folder = dir.to_string_lossy().into_owned();
    if let Err(e) = change_path(|path| path_without(path, &folder)) {
        notes.push(format!("Your Path was not changed: {e}"));
    }
    let menu = shortcut::programs_folder()?.join(MENU_LINK);
    if is_our_link(&menu, dir) {
        remove_file(&menu, &mut notes);
    }
    for name in [CLI_EXE, TRAY_EXE] {
        for suffix in ["", ".old", ".new"] {
            remove_file(&sibling(&dir.join(name), suffix), &mut notes);
        }
    }
    // Succeeds only when the folder is empty.
    let _ = fs::remove_dir(dir);
    reg_delete_key(Root::User, UNINSTALL_KEY)?;
    Ok(notes)
}

fn remove_data(notes: &mut Vec<String>) {
    match settings::load() {
        Ok(saved) => {
            for record in &saved.shortcuts {
                match shortcut::remove(record) {
                    Ok(Removed::KeptBecauseChanged) => notes.push(format!(
                        "Kept {} because it was changed after Positron created it",
                        record.path
                    )),
                    Err(e) => notes.push(format!("Could not remove {}: {e}", record.path)),
                    Ok(_) => {}
                }
            }
        }
        Err(e) => notes.push(format!("Browser shortcuts were kept: {e}")),
    }
    if let (Ok(file), Ok(dir)) = (settings::file(), settings::dir()) {
        remove_file(&file, notes);
        let _ = fs::remove_dir(dir);
    }
}

/// Deletes a file, waiting briefly for a program that is just ending.
fn remove_file(path: &Path, notes: &mut Vec<String>) {
    for attempt in 0.. {
        match fs::remove_file(path) {
            Ok(()) => return,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(_) if attempt < 20 => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                notes.push(format!("Could not remove {}: {e}", path.display()));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: &str = r"C:\Users\a\AppData\Local\Programs\Positron RAM";

    #[test]
    fn path_is_extended_once_and_restored_exactly() {
        for original in ["", r"%USERPROFILE%\bin;C:\Tools", r"C:\Tools;", r"C:\A;;C:\B"] {
            let added = path_with(original, HERE).unwrap();
            assert!(added.starts_with(original), "existing entries stay first and unchanged");
            assert_eq!(path_with(&added, HERE), None, "no duplicate entry");
            let removed = path_without(&added, HERE).unwrap();
            assert_eq!(removed, original);
        }
        assert_eq!(path_without(r"C:\Tools", HERE), None);
    }

    #[test]
    fn path_entries_match_despite_case_quotes_and_slashes() {
        let entry = format!("\"{}\\\"", HERE.to_uppercase());
        assert_eq!(path_with(&entry, HERE), None);
        assert_eq!(path_without(&format!("C:\\A;{entry};C:\\B"), HERE).unwrap(), r"C:\A;C:\B");
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("junk", "0.0.1"));
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("positron-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn files_are_replaced_and_leave_nothing_behind() {
        let dir = folder("replace");
        for text in ["one", "two"] {
            let bytes = text.as_bytes();
            replace_files(&dir, &[(CLI_EXE, bytes), (TRAY_EXE, bytes)]).unwrap();
            assert_eq!(fs::read(dir.join(TRAY_EXE)).unwrap(), bytes);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_replacement_restores_the_old_version() {
        let dir = folder("rollback");
        replace_files(&dir, &[(CLI_EXE, b"old"), (TRAY_EXE, b"old")]).unwrap();
        // Deny renaming the second file by holding it open without sharing.
        use std::os::windows::fs::OpenOptionsExt;
        let lock =
            fs::OpenOptions::new().read(true).share_mode(1).open(dir.join(TRAY_EXE)).unwrap();
        assert!(replace_files(&dir, &[(CLI_EXE, b"new"), (TRAY_EXE, b"new")]).is_err());
        drop(lock);
        assert_eq!(fs::read(dir.join(CLI_EXE)).unwrap(), b"old");
        assert_eq!(fs::read(dir.join(TRAY_EXE)).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
