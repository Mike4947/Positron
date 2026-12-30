//! Runs the detection and closing code against real processes and windows.
//! Needs a desktop session, which GitHub's Windows runners have.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use positron_core::apps::WebApp;
use positron_core::detect::{Confidence, Kind};
use positron_core::scan;
use positron_core::settings::custom_app;
use positron_core::switch::{self, CloseError, End, Outcome, Steps, Target};

/// The fake app, installed in a folder laid out like an Electron app.
struct FakeApp {
    dir: PathBuf,
    app: WebApp,
    process: Child,
}

fn fake_program() -> PathBuf {
    // Cargo versions differ in where they put the test itself, but the example is
    // always in `examples` inside a folder above it.
    let test = std::env::current_exe().unwrap();
    test.ancestors()
        .map(|dir| dir.join(r"examples\fake_app.exe"))
        .find(|path| path.is_file())
        .expect("run the tests with plain \"cargo test\", which also builds the examples")
}

impl FakeApp {
    /// `name` must be unique, because tests run at the same time.
    fn start(name: &str, args: &[&str]) -> Self {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("positron-fake-{name}-{id}"));
        fs::create_dir_all(dir.join("resources")).unwrap();
        for file in ["icudtl.dat", "chrome_100_percent.pak", r"resources\app.asar"] {
            fs::write(dir.join(file), b"stand-in").unwrap();
        }
        let exe = format!("{name}-{id}.exe");
        fs::copy(fake_program(), dir.join(&exe)).unwrap();
        let process = Command::new(dir.join(&exe)).args(args).current_dir(&dir).spawn().unwrap();
        let app = custom_app(name, "https://web.example.com/", &exe).unwrap();
        let fake = Self { dir, app, process };
        let deadline = Instant::now() + Duration::from_secs(20);
        while fake.target().is_none_or(|t| t.windows.is_empty()) {
            assert!(Instant::now() < deadline, "the fake app did not open its window");
            std::thread::sleep(Duration::from_millis(100));
        }
        fake
    }

    fn target(&self) -> Option<Target> {
        switch::find(&self.app).unwrap()
    }

    fn is_running(&mut self) -> bool {
        self.process.try_wait().unwrap().is_none()
    }
}

impl Drop for FakeApp {
    fn drop(&mut self) {
        // Ends only the process this test started.
        let _ = self.process.kill();
        let _ = self.process.wait();
        for _ in 0..50 {
            if fs::remove_dir_all(&self.dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Fixed answers in place of a user, and no real browser.
#[derive(Default)]
struct Answers {
    web_fails: bool,
    works: bool,
    agrees: bool,
    asked_to_close: Option<String>,
    outcomes: Vec<String>,
}

impl Steps for Answers {
    fn open_web(&mut self) -> bool {
        !self.web_fails
    }
    fn web_version_works(&mut self) -> bool {
        self.works
    }
    fn agrees_to_close(&mut self, target: &Target) -> bool {
        self.asked_to_close = Some(target.question());
        self.agrees
    }
    fn look_again(&mut self, outcome: &Outcome) -> bool {
        self.outcomes.push(switch::describe("Fake", outcome));
        false
    }
}

const WAIT: Duration = Duration::from_secs(3);

fn yes() -> Answers {
    Answers { works: true, agrees: true, ..Default::default() }
}

#[test]
fn renamed_electron_app_is_found_and_its_terminal_is_not_counted() {
    let fake = FakeApp::start("detected", &["--helper", "--terminal"]);
    let scan = scan::run().unwrap();
    let group = scan.groups.iter().find(|g| fake.app.matches(g)).unwrap();
    assert_eq!(group.verdict.kind, Kind::Electron(Confidence::High));
    assert_eq!((group.members.len(), group.instances, group.unmeasured), (2, 1, 0));
    assert!(group.private_ws > 0);
    let path = Path::new(group.path.as_deref().unwrap());
    assert_eq!(
        fs::canonicalize(path).unwrap().parent(),
        fs::canonicalize(&fake.dir).ok().as_deref()
    );

    let target = fake.target().unwrap();
    assert_eq!(target.windows.len(), 1);
    assert_eq!(target.started, ["cmd.exe"]);
    assert!(target.question().contains("may end too: cmd.exe"));
}

#[test]
fn closing_waits_for_the_whole_tree() {
    let mut fake = FakeApp::start("closes", &["--helper"]);
    let mut answers = yes();
    let end = switch::guided(&fake.app, &mut answers, Duration::from_secs(15)).unwrap();
    assert_eq!(end, End::Finished(Outcome::Exited));
    assert!(answers.asked_to_close.unwrap().contains("Fake app – draft & notes"));
    assert!(!fake.is_running());
    assert!(fake.target().is_none());
}

#[test]
fn declining_either_question_leaves_the_app_alone() {
    let mut fake = FakeApp::start("declined", &[]);
    let mut first = Answers::default();
    assert_eq!(switch::guided(&fake.app, &mut first, WAIT).unwrap(), End::Declined);
    assert!(first.asked_to_close.is_none(), "closing is not even offered");
    let mut second = Answers { works: true, ..Default::default() };
    assert_eq!(switch::guided(&fake.app, &mut second, WAIT).unwrap(), End::Declined);
    assert!(second.asked_to_close.is_some());
    let mut failed = Answers { web_fails: true, ..yes() };
    assert_eq!(switch::guided(&fake.app, &mut failed, WAIT).unwrap(), End::WebNotOpened);

    std::thread::sleep(Duration::from_millis(500));
    assert!(fake.is_running());
    assert_eq!(fake.target().unwrap().windows.len(), 1, "its window is still open");
}

#[test]
fn an_app_that_stays_in_the_tray_is_reported_and_not_forced() {
    let mut fake = FakeApp::start("tray", &["--on-close", "hide"]);
    let mut answers = yes();
    let end = switch::guided(&fake.app, &mut answers, WAIT).unwrap();
    assert_eq!(end, End::Finished(Outcome::InBackground(1)));
    assert!(answers.outcomes[0].contains("right-click its icon near the clock"));
    assert!(fake.is_running());
    // With no window left there is nothing polite to close.
    let again = switch::guided(&fake.app, &mut yes(), WAIT).unwrap();
    assert_eq!(again, End::NotClosed(CloseError::NoWindow));
    assert!(fake.is_running());
}

#[test]
fn a_save_prompt_is_respected() {
    let mut fake = FakeApp::start("prompt", &["--on-close", "ask"]);
    let mut answers = yes();
    let end = switch::guided(&fake.app, &mut answers, WAIT).unwrap();
    assert_eq!(end, End::Finished(Outcome::WindowOpen(vec!["Save your changes?".into()])));
    assert!(fake.is_running());
}

#[test]
fn a_process_that_ended_after_the_question_receives_nothing() {
    let mut fake = FakeApp::start("vanished", &[]);
    let target = fake.target().unwrap();
    fake.process.kill().unwrap();
    fake.process.wait().unwrap();
    assert_eq!(target.request_close(), Err(CloseError::Changed));
    assert_eq!(target.wait(WAIT), Outcome::Exited);
}

#[test]
fn windows_components_are_never_offered() {
    let app = custom_app("Explorer", "https://web.example.com/", "explorer.exe").unwrap();
    // Without a running Explorer there is nothing to find, which is also safe.
    assert!(!matches!(switch::find(&app), Ok(Some(_))));
}
