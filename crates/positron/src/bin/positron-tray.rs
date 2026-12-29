//! The tray app. It also removes Positron, because Windows needs a program
//! without a console window for that.

#![windows_subsystem = "windows"]

use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::{env, fs, io};

use positron_core::dialog::{tell, Dialog, CANCEL};
use positron_core::{install, scan, settings, tray, win};
use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
};
use windows_sys::Win32::System::Threading::{
    WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_SYNCHRONIZE,
};

fn main() -> ExitCode {
    win::harden_dll_search();
    let args: Vec<String> =
        env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let has = |name: &str| args.iter().any(|a| a == name);
    let silent = has("--silent");
    let result = match args.first().map(String::as_str) {
        Some("--uninstall") => begin_removal(silent, has("--keep-data")),
        Some("--finish-uninstall") => {
            let result = finish_removal(&args[1..], silent, has("--keep-data"));
            if let Err(e) = &result {
                if !silent {
                    tell("Positron could not be removed completely", &e.to_string());
                }
            }
            delete_copy_later();
            return if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
        }
        _ => tray::run(has("--login")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !silent {
                tell("Positron could not finish", &e.to_string());
            }
            ExitCode::FAILURE
        }
    }
}

/// Asks, then continues from a temporary copy, because a running program
/// cannot delete its own file.
fn begin_removal(silent: bool, mut keep_data: bool) -> io::Result<()> {
    const REMOVE: i32 = 101;
    if !silent {
        let count = settings::load().map(|s| s.shortcuts.len()).unwrap_or(0);
        let label = match count {
            0 => "Also remove my settings".to_string(),
            1 => "Also remove my settings and the browser shortcut Positron created".to_string(),
            n => format!("Also remove my settings and the {n} browser shortcuts Positron created"),
        };
        let (button, remove_data) = Dialog {
            heading: "Remove Positron?",
            text: "Your desktop apps and browser are not affected.",
            buttons: &[(REMOVE, "Remove"), (CANCEL, "Cancel")],
            checkbox: Some((&label, !keep_data)),
        }
        .show();
        if button != REMOVE {
            return Ok(());
        }
        keep_data = !remove_data;
    }

    let own = env::current_exe()?;
    let dir = own.parent().ok_or(io::ErrorKind::NotFound)?;
    let copy = temporary_copy(&own)?;
    // Windows deletes the copy when the last handle closes. The child inherits
    // this one and passes it on in `delete_copy_later`.
    let guard = fs::OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&copy)?;
    // SAFETY: the handle is open; this only marks it as inheritable.
    unsafe {
        SetHandleInformation(guard.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
    };
    let mut command = Command::new(&copy);
    command.arg("--finish-uninstall").arg(dir).arg(std::process::id().to_string());
    if silent {
        command.arg("--silent");
    }
    if keep_data {
        command.arg("--keep-data");
    }
    // Not the install folder, which is about to be removed.
    command.current_dir(env::temp_dir()).spawn().map(drop)
}

fn temporary_copy(own: &Path) -> io::Result<PathBuf> {
    let copy = env::temp_dir().join(format!("positron-uninstall-{}.exe", std::process::id()));
    fs::copy(own, &copy)?;
    Ok(copy)
}

/// A program's file cannot be deleted while it still runs, not even by its own
/// closing handles. So a Windows tool inherits the delete-on-close handle, does
/// nothing for two seconds and ends, which deletes the file.
fn delete_copy_later() {
    let tool = Path::new(&scan::windows_dir()).join(r"System32\waitfor.exe");
    // If this fails, one file stays in the temporary folder.
    let _ = Command::new(tool)
        .args(["/t", "2", "PositronRemoved"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

fn finish_removal(args: &[String], silent: bool, keep_data: bool) -> io::Result<()> {
    let [dir, parent, ..] = args else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let dir = Path::new(dir);
    // Only ever act on a folder that holds an installed Positron.
    if !dir.is_absolute() || !dir.join(install::TRAY_EXE).is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Positron is not installed there"));
    }
    if let Some(process) =
        parent.parse().ok().and_then(|pid| win::open_process(pid, PROCESS_SYNCHRONIZE))
    {
        // SAFETY: the handle is open for the whole wait.
        unsafe { WaitForSingleObject(win::raw(&process), 10_000) };
    }
    let notes = install::uninstall(dir, keep_data)?;
    if !silent {
        tell("Positron was removed", &notes.join("\n"));
    }
    if silent && !notes.is_empty() {
        return Err(io::Error::other(notes.join("; ")));
    }
    Ok(())
}
