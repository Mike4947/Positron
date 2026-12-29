//! Installs or updates Positron for the current user.
//!
//! PositronSetup.exe                 asks before doing anything
//! PositronSetup.exe --silent        installs without questions
//!     --login                       also starts Positron at login
//!     --add-to-path                 also makes "positron" work in a terminal
//!     --allow-downgrade             replaces a newer version

#![windows_subsystem = "windows"]

use std::path::Path;
use std::process::{Command, ExitCode};

use positron_core::dialog::{tell, Dialog, CANCEL};
use positron_core::install::{self, Choices};
use positron_core::{win, VERSION};

static CLI: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/positron.exe"));
static TRAY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/positron-tray.exe"));

const GO: i32 = 101;

struct Flags {
    silent: bool,
    login: bool,
    path: bool,
    downgrade: bool,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Flags, String> {
    let mut flags = Flags { silent: false, login: false, path: false, downgrade: false };
    for arg in args {
        match arg.as_str() {
            "--silent" => flags.silent = true,
            "--login" => flags.login = true,
            "--add-to-path" => flags.path = true,
            "--allow-downgrade" => flags.downgrade = true,
            other => return Err(format!("Setup does not have the option {other}.")),
        }
    }
    Ok(flags)
}

fn main() -> ExitCode {
    win::harden_dll_search();
    let args = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned());
    let silent = std::env::args_os().any(|a| a == "--silent");
    match parse(args).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // Reaches a log when the output is redirected.
            eprintln!("{message}");
            if !silent {
                tell("Positron was not installed", &message);
            }
            ExitCode::FAILURE
        }
    }
}

fn run(flags: Flags) -> Result<(), String> {
    if CLI.is_empty() || TRAY.is_empty() {
        return Err("This setup was built without the programs. Use scripts\\build.ps1.".into());
    }
    let dir = install::default_dir().map_err(|e| e.to_string())?;
    let current = install::installed_version();
    let newer = current.as_deref().is_some_and(|v| install::is_newer(v, VERSION));
    if flags.silent {
        if newer && !flags.downgrade {
            return Err("A newer version is installed. Use --allow-downgrade to replace it.".into());
        }
        let choices = Choices { start_at_login: flags.login.then_some(true) };
        let was_running = install::install(&dir, CLI, TRAY, choices).map_err(|e| e.to_string())?;
        if flags.path {
            install::add_to_path(&dir).map_err(|e| e.to_string())?;
        }
        if was_running {
            start(&dir, true)?;
        }
        return Ok(());
    }
    with_dialogs(&dir, current.as_deref(), newer)
}

fn with_dialogs(dir: &Path, current: Option<&str>, newer: bool) -> Result<(), String> {
    let heading = match current {
        None => format!("Install Positron {VERSION}?"),
        Some(v) if v == VERSION => format!("Install Positron {VERSION} again?"),
        Some(v) if newer => format!("Replace Positron {v} with the older {VERSION}?"),
        Some(v) => format!("Update Positron from {v} to {VERSION}?"),
    };
    let ask = Dialog {
        heading: &heading,
        text: &format!(
            "It installs for you only, without administrator rights, in\n{}\n\nPositron shows what \
             is using RAM and helps you use web versions of desktop apps in your own browser. It \
             does not limit RAM use and never closes anything without asking.",
            dir.display()
        ),
        buttons: &[(CANCEL, "Cancel"), (GO, "Install")],
        checkbox: Some(("Start Positron when I log in", install::starts_at_login())),
    };
    let (button, login) = ask.show();
    if button != GO {
        return Ok(());
    }
    let choices = Choices { start_at_login: Some(login) };
    install::install(dir, CLI, TRAY, choices).map_err(|e| e.to_string())?;

    let on_path = install::is_on_path(dir);
    let done = Dialog {
        heading: "Positron is installed",
        text: "Start it now to put its icon near the clock, or later from the Start menu.",
        buttons: &[(CANCEL, "Close"), (GO, "Start Positron")],
        checkbox: (!on_path)
            .then_some(("Let me type \"positron\" in a new terminal (changes my Path)", false)),
    };
    let (button, path) = done.show();
    if path && !on_path {
        if let Err(e) = install::add_to_path(dir) {
            tell("Your Path was not changed", &e.to_string());
        }
    }
    if button == GO {
        start(dir, false)?;
    }
    Ok(())
}

fn start(dir: &Path, quiet: bool) -> Result<(), String> {
    let mut command = Command::new(dir.join(install::TRAY_EXE));
    if quiet {
        command.arg("--login");
    }
    command
        .current_dir(dir)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Positron is installed but did not start: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_strict_and_everything_optional_is_off() {
        let flags = parse(["--silent".to_string()].into_iter()).unwrap();
        assert!(flags.silent && !flags.login && !flags.path && !flags.downgrade);
        assert!(parse(["/S".to_string()].into_iter()).is_err());
    }
}
