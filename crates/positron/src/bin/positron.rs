//! The command line. Every command does one job and exits.

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

use positron_core::apps::{self, WebApp};
use positron_core::browser::{self, Browser, BrowserId};
use positron_core::com::Com;
use positron_core::compare::{self, Options, Ui};
use positron_core::settings::{
    self, Settings, MAX_CUSTOM_APPS, MAX_NEVER_COMPRESS, MAX_TARGET, MIN_TARGET,
};
use positron_core::shortcut::{self, Removed};
use positron_core::switch::{self, End, Outcome, Target, PATIENCE};
use positron_core::{compress, memory, process, report, scan, win, VERSION};

const HELP: &str = "\
Positron shows what is using RAM, compresses minimised Electron apps and moves desktop apps into
the browser you already run.

  positron scan [--top N] [--json]      Show RAM use and the largest apps, then exit
  positron compress [program.exe]       Compress minimised and hidden Electron apps now
  positron apps                         List apps that have a web version
  positron open <app>                   Open the web version in your browser
  positron switch <app>                 Open the web version, then offer to close the desktop app
  positron shortcut add <app>           Add an \"Open in browser\" Start menu shortcut
  positron shortcut remove <app>        Remove that shortcut
  positron map add <name> <https address> [program.exe]
                                        Add your own app
  positron map remove <app>             Remove an app you added
  positron compare <app> [--trials N] [--csv file]
                                        Measure desktop against web, in three pairs unless you
                                        ask for more
  positron settings                     Show settings
  positron settings target <percent>    Set the RAM target
  positron settings browser chrome|edge Choose the browser
  positron settings compress on|off     Compress minimised apps when RAM is above the target
  positron settings compress never|allow <program.exe>
                                        Leave one app alone, or stop doing so
  positron startup-apps                 Open the Windows page for apps that start at login
  positron version";

/// A message for the user; the process exits with code 1.
type Failure = String;

fn text(error: impl std::fmt::Display) -> Failure {
    error.to_string()
}

fn main() -> ExitCode {
    win::harden_dll_search();
    let args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // Set when the tray opens a console window for this command.
    let (args, pause) = match args.as_slice() {
        [rest @ .., "--pause"] => (rest.to_vec(), true),
        all => (all.to_vec(), false),
    };
    let code = match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("positron: {message}");
            ExitCode::FAILURE
        }
    };
    if pause {
        ask("\nPress Enter to close this window.");
    }
    code
}

fn run(args: &[&str]) -> Result<(), Failure> {
    match args {
        ["scan", options @ ..] => do_scan(options),
        ["compress"] => do_compress(None),
        ["compress", program] => do_compress(Some(program)),
        ["apps"] => list_apps(),
        ["open", id] => open(id),
        ["switch", id] => do_switch(id),
        ["shortcut", "add", id] => add_shortcut(id),
        ["shortcut", "remove", id] => remove_shortcut(id),
        ["map", "add"] => add_map_with_questions(),
        ["map", "add", name, url] => add_map(name, url, ""),
        ["map", "add", name, url, exe] => add_map(name, url, exe),
        ["map", "remove", id] => remove_map(id),
        ["compare", id, options @ ..] => do_compare(id, options),
        ["settings"] => show_settings(),
        ["settings", "target", value] => set_target(value),
        ["settings", "browser", value] => set_browser(value),
        ["settings", "compress", "on"] => set_compress(true),
        ["settings", "compress", "off"] => set_compress(false),
        ["settings", "compress", "never", program] => set_never_compress(program, true),
        ["settings", "compress", "allow", program] => set_never_compress(program, false),
        ["startup-apps"] => {
            if switch::open_startup_settings() {
                Ok(())
            } else {
                Err("Windows did not open the Startup apps page. Find it in Settings, Apps.".into())
            }
        }
        ["version" | "--version" | "-V"] => {
            say(&format!("positron {VERSION}"));
            Ok(())
        }
        [] | ["help" | "--help" | "-h" | "/?"] => {
            say(HELP);
            Ok(())
        }
        _ => Err("that command was not understood. Run \"positron help\" for the list.".into()),
    }
}

/// Prints a line. A closed pipe is not an error worth reporting.
fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
}

/// Reads one line. `None` at the end of input.
fn ask(question: &str) -> Option<String> {
    let mut out = io::stdout();
    let _ = write!(out, "{question} ");
    let _ = out.flush();
    let mut line = String::new();
    let read = io::stdin().lock().read_line(&mut line).ok()?;
    if !io::stdin().is_terminal() {
        say("");
    }
    (read > 0).then(|| line.trim().to_string())
}

/// Only a clear yes counts. Anything else, or no input at all, is a no.
fn confirm(question: &str) -> bool {
    ask(&format!("{question} [y/N]")).is_some_and(|a| is_yes(&a))
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.to_lowercase().as_str(), "y" | "yes")
}

fn load() -> Result<Settings, Failure> {
    settings::load().map_err(|e| format!("could not read the settings: {e}"))
}

fn find_app(settings: &Settings, id: &str) -> Result<WebApp, Failure> {
    apps::all(settings).into_iter().find(|a| a.id.eq_ignore_ascii_case(id)).ok_or_else(|| {
        format!("there is no app called \"{id}\". Run \"positron apps\" for the list.")
    })
}

fn browser(settings: &Settings) -> Result<Browser, Failure> {
    browser::choose(settings).ok_or_else(|| "neither Chrome nor Edge was found on this PC".into())
}

fn do_scan(options: &[&str]) -> Result<(), Failure> {
    let (mut top, mut json) = (12, false);
    let mut rest = options.iter();
    while let Some(option) = rest.next() {
        match *option {
            "--json" => json = true,
            "--top" => {
                top = rest
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| (1..=1000).contains(n))
                    .ok_or("--top needs a number from 1 to 1000")?;
            }
            other => return Err(format!("scan does not have the option {other}")),
        }
    }
    let settings = load()?;
    let scan = scan::run().map_err(|e| format!("the scan failed: {e}"))?;
    let output = if json {
        report::scan_json(&scan, &settings, top)
    } else {
        report::scan_text(&scan, &settings, top)
    };
    say(output.trim_end());
    Ok(())
}

/// The middle of five readings, because other programs move it all the time.
fn available() -> Result<u64, Failure> {
    let mut readings = Vec::new();
    for _ in 0..5 {
        readings.push(memory::physical().map_err(text)?.available);
        std::thread::sleep(Duration::from_millis(200));
    }
    readings.sort_unstable();
    Ok(readings[2])
}

fn do_compress(program: Option<&str>) -> Result<(), Failure> {
    let settings = load()?;
    let _com = Com::new();
    let before = available()?;
    let answers = compress::now(&settings, program).map_err(text)?;
    if answers.is_empty() {
        say(&match program {
            Some(program) => format!("No Electron app called {program} is running."),
            None => "No Electron apps are running.".into(),
        });
        return Ok(());
    }
    say(&report::compress_text(&answers));
    if answers.iter().any(|(_, result)| result.is_ok()) {
        say("\nWaiting 30 seconds for Windows to finish compressing...");
        std::thread::sleep(Duration::from_secs(30));
        say(&report::available_text(before, available()?));
    }
    Ok(())
}

fn list_apps() -> Result<(), Failure> {
    let settings = load()?;
    for app in apps::all(&settings) {
        let origin = if app.custom { " (added by you)" } else { "" };
        say(&format!("{:<12} {}{origin}\n             {}", app.id, app.name, app.url.as_str()));
    }
    match browser(&settings) {
        Ok(browser) => say(&format!("\nOpens in {}.", browser.id.name())),
        Err(message) => say(&format!("\nWarning: {message}.")),
    }
    Ok(())
}

fn open_in(app: &WebApp, browser: &Browser) -> Result<(), Failure> {
    if let Ok(processes) = process::snapshot() {
        if let Some(warning) = browser::second_browser_warning(&processes, browser.id) {
            say(&warning);
        }
    }
    browser::open(browser, &app.url)
        .map_err(|e| format!("could not start {}: {e}", browser.id.name()))?;
    say(&format!("Opened {} in {}.", app.url.as_str(), browser.id.name()));
    say(app.caution);
    Ok(())
}

fn open(id: &str) -> Result<(), Failure> {
    let settings = load()?;
    open_in(&find_app(&settings, id)?, &browser(&settings)?)
}

struct ConsoleSteps<'a> {
    app: &'a WebApp,
    browser: Browser,
}

impl switch::Steps for ConsoleSteps<'_> {
    fn open_web(&mut self) -> bool {
        match open_in(self.app, &self.browser) {
            Ok(()) => true,
            Err(message) => {
                eprintln!("positron: {message}");
                false
            }
        }
    }
    fn web_version_works(&mut self) -> bool {
        say("\nSign in there and check that everything you need works.");
        confirm("Does the web version do what you need?")
    }
    fn agrees_to_close(&mut self, target: &Target) -> bool {
        say(&format!("\n{}\n", target.question()));
        confirm(&format!("Ask {} to close now?", self.app.name))
    }
    fn look_again(&mut self, outcome: &Outcome) -> bool {
        say(&switch::describe(&self.app.name, outcome));
        *outcome != Outcome::Exited && confirm("Look again?")
    }
}

fn do_switch(id: &str) -> Result<(), Failure> {
    let settings = load()?;
    let app = find_app(&settings, id)?;
    let mut steps = ConsoleSteps { app: &app, browser: browser(&settings)? };
    let end = switch::guided(&app, &mut steps, PATIENCE).map_err(text)?;
    let name = &app.name;
    match end {
        End::WebNotOpened => return Err("nothing was closed".into()),
        End::DesktopNotRunning => {
            say(&format!("The {name} desktop app is not running, so there is nothing to close."));
        }
        End::Declined => say(&format!("Nothing was closed. {name} is running as before.")),
        End::NotClosed(reason) => return Err(reason.to_string()),
        End::Finished(_) => say(&format!(
            "\nTo stop {name} from starting at login, run \"positron startup-apps\" and turn it off."
        )),
    }
    Ok(())
}

fn add_shortcut(id: &str) -> Result<(), Failure> {
    let settings = load()?;
    let app = find_app(&settings, id)?;
    let browser = browser(&settings)?;
    let path = shortcut::create(&app, &browser).map_err(text)?;
    say(&format!(
        "Created {}\nIt opens {} in {} and works even when Positron is closed.\n{}",
        path.display(),
        app.url.as_str(),
        browser.id.name(),
        app.caution
    ));
    Ok(())
}

fn remove_shortcut(id: &str) -> Result<(), Failure> {
    let settings = load()?;
    let app = find_app(&settings, id)?;
    let suffix = format!("\\{}", shortcut::link_name(&app));
    let record = settings
        .shortcuts
        .iter()
        .find(|r| r.path.ends_with(&suffix))
        .ok_or_else(|| format!("Positron has not created a shortcut for {}", app.name))?;
    let result = shortcut::remove(record).map_err(text)?;
    settings::update(|s| s.shortcuts.retain(|r| r.path != record.path)).map_err(text)?;
    say(match result {
        Removed::Deleted => "Removed the shortcut.",
        Removed::AlreadyGone => "The shortcut was already gone.",
        Removed::KeptBecauseChanged => {
            "The shortcut was changed after Positron created it, so it was left in place."
        }
    });
    Ok(())
}

fn add_map_with_questions() -> Result<(), Failure> {
    let field = |question: &str| ask(question).ok_or("nothing was added".to_string());
    let name = field("App name:")?;
    let url = field("Web address, starting with https://:")?;
    let exe = field("Desktop program, such as slack.exe (Enter to skip):")?;
    add_map(&name, &url, &exe)
}

fn add_map(name: &str, url: &str, exe: &str) -> Result<(), Failure> {
    let app = settings::custom_app(name, url, exe)?;
    let current = load()?;
    if apps::all(&current).iter().any(|a| a.id == app.id) {
        return Err(format!("an app called \"{}\" already exists", app.id));
    }
    if current.custom_apps.len() >= MAX_CUSTOM_APPS {
        return Err(format!("you can add at most {MAX_CUSTOM_APPS} apps"));
    }
    say(&format!("{} will open {}\nSite: {}", app.name, app.url.as_str(), app.url.host()));
    if app.url.is_punycode() {
        say("Careful: this is an internationalised name and may imitate a site you know.");
    }
    if !confirm("Do you trust this site and want to add it?") {
        say("Nothing was added.");
        return Ok(());
    }
    let id = app.id.clone();
    settings::update(|s| s.custom_apps.push(app)).map_err(text)?;
    say(&format!("Added. Open it with \"positron open {id}\"."));
    Ok(())
}

fn remove_map(id: &str) -> Result<(), Failure> {
    let app = find_app(&load()?, id)?;
    if !app.custom {
        return Err(format!("{} is built in and cannot be removed", app.name));
    }
    settings::update(|s| s.custom_apps.retain(|a| a.id != app.id)).map_err(text)?;
    say(&format!("Removed {}.", app.name));
    Ok(())
}

fn show_settings() -> Result<(), Failure> {
    let settings = load()?;
    let chosen = match (settings.browser, browser(&settings)) {
        (Some(wanted), Ok(found)) if wanted != found.id => {
            format!("{} ({} was not found)", found.id.name(), wanted.name())
        }
        (Some(_), Ok(found)) => found.id.name().to_string(),
        (None, Ok(found)) => format!("{} (chosen automatically)", found.id.name()),
        (_, Err(message)) => message,
    };
    let compress = if settings.compresses() { "on" } else { "off" };
    say(&format!("RAM target  {}%\nBrowser     {chosen}\nCompress    {compress}", settings.target));
    if !settings.never_compress.is_empty() {
        say(&format!("            never {}", settings.never_compress.join(", ")));
    }
    if let Ok(file) = settings::file() {
        say(&format!("File        {}", file.display()));
    }
    Ok(())
}

fn set_target(value: &str) -> Result<(), Failure> {
    let target = value
        .trim_end_matches('%')
        .parse()
        .ok()
        .filter(|t| (MIN_TARGET..=MAX_TARGET).contains(t))
        .ok_or_else(|| format!("the target must be from {MIN_TARGET} to {MAX_TARGET}"))?;
    settings::update(|s| s.target = target).map_err(text)?;
    say(&format!(
        "The target is now {target}%. It sets when you are told, not a limit on RAM use."
    ));
    Ok(())
}

fn set_browser(value: &str) -> Result<(), Failure> {
    let id = BrowserId::from_id(value).ok_or("choose chrome or edge")?;
    if !browser::installed().iter().any(|b| b.id == id) {
        return Err(format!("{} was not found on this PC", id.name()));
    }
    settings::update(|s| s.browser = Some(id)).map_err(text)?;
    say(&format!("Web versions now open in {}.", id.name()));
    Ok(())
}

fn set_compress(on: bool) -> Result<(), Failure> {
    settings::update(|s| s.compress = Some(on)).map_err(text)?;
    say(if on {
        "While the tray app runs, it compresses Electron apps that have been minimised for five \
         minutes, if RAM is above your target and the PC is on mains power."
    } else {
        "The tray app no longer compresses apps by itself. \"positron compress\" still works."
    });
    Ok(())
}

fn set_never_compress(program: &str, never: bool) -> Result<(), Failure> {
    if !settings::is_program_name(program) {
        return Err("give a plain file name, such as slack.exe".into());
    }
    let program = program.to_lowercase();
    let saved =
        settings::update(|s| s.set_never_compress(&program, never)).map_err(text)?.never_compress;
    if never && !saved.contains(&program) {
        return Err(format!("you can leave at most {MAX_NEVER_COMPRESS} apps alone"));
    }
    say(&format!("Positron will {} {program}.", if never { "never compress" } else { "compress" }));
    Ok(())
}

struct Console;

impl Ui for Console {
    fn say(&mut self, line: &str) {
        say(line);
    }
    fn yes(&mut self, question: &str) -> Option<bool> {
        loop {
            match ask(&format!("{question} [y/n, q to stop]"))?.to_lowercase().as_str() {
                "y" | "yes" => return Some(true),
                "n" | "no" => return Some(false),
                "q" | "quit" => return None,
                _ => {}
            }
        }
    }
}

fn do_compare(id: &str, options: &[&str]) -> Result<(), Failure> {
    let settings = load()?;
    let app = find_app(&settings, id)?;
    let browser = browser(&settings)?;
    let mut plan = Options::standard(settings.target);
    let mut file = None;
    let mut rest = options.iter();
    while let Some(option) = rest.next() {
        let value = *rest.next().ok_or_else(|| format!("{option} needs a value"))?;
        let number = || {
            value
                .parse::<u64>()
                .ok()
                .filter(|n| (1..=600).contains(n))
                .ok_or_else(|| format!("{option} needs a number from 1 to 600"))
        };
        match *option {
            "--csv" => file = Some(value),
            "--settle" => plan.settle = Duration::from_secs(number()?),
            "--sample" => plan.sample = Duration::from_secs(number()?),
            "--trials" => plan.trials = number()?.min(20) as usize,
            other => return Err(format!("compare does not have the option {other}")),
        }
    }
    let minutes = ((plan.settle + plan.sample).as_secs() * 2 * plan.trials as u64).div_ceil(60);
    say(&format!(
        "This compares {} on the desktop with its web version in {}.\n\
         It measures {} pairs, in alternating order, for about {minutes} min plus your own steps.\n\
         Keep unrelated apps, downloads and tabs as they are until the end.",
        app.name,
        browser.id.name(),
        plan.trials
    ));
    let Some((results, confirmed)) =
        compare::run(&app, &browser, &plan, &mut Console).map_err(text)?
    else {
        say("\nStopped. No result was produced.");
        return Ok(());
    };
    say(&compare::report(&app, &browser, &plan, &results, &confirmed));
    if let Some(file) = file {
        std::fs::write(file, compare::csv(&results))
            .map_err(|e| format!("could not write {file}: {e}"))?;
        say(&format!("Every reading was written to {file}."));
    }
    Ok(())
}
