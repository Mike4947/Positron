//! A guided comparison of an app's desktop and web versions.
//!
//! The result is the difference in RAM used by the whole system, which already
//! contains the browser's growth and Positron itself. It is never the desktop
//! app's own figure, because part of that moves into the browser.

use std::io;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Threading::GetSystemTimes;

use crate::apps::WebApp;
use crate::browser::{is_running, Browser};
use crate::memory::{self, MIB};
use crate::scan::{self, Scan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub settle: Duration,
    pub sample: Duration,
    pub trials: usize,
    pub target: u8,
}

impl Options {
    pub fn standard(target: u8) -> Self {
        Self { settle: Duration::from_secs(30), sample: Duration::from_secs(60), trials: 3, target }
    }

    pub fn is_standard(&self) -> bool {
        *self == Self::standard(self.target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Desktop,
    Web,
}

impl Case {
    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Web => "web",
        }
    }
}

/// Alternates the order so that slow drift does not favour one side.
pub fn order(trial: usize) -> [Case; 2] {
    if trial % 2 == 0 {
        [Case::Desktop, Case::Web]
    } else {
        [Case::Web, Case::Desktop]
    }
}

#[derive(Clone, Debug)]
pub struct Reading {
    pub used: u64,
    pub percent: f64,
    pub commit: u64,
}

#[derive(Clone, Debug)]
pub struct CaseResult {
    pub trial: usize,
    pub case: Case,
    pub readings: Vec<Reading>,
    pub seconds_above: usize,
    pub cpu_percent: f64,
    /// Private working set of the browser at the end, if it could be read.
    pub browser: Option<u64>,
    /// Private working set of every Positron process at the end.
    pub positron: u64,
    pub flags: Vec<String>,
}

impl CaseResult {
    fn median(&self, value: impl Fn(&Reading) -> u64) -> f64 {
        median(self.readings.iter().map(|r| value(r) as f64).collect()) / MIB
    }

    pub fn used_mib(&self) -> f64 {
        self.median(|r| r.used)
    }

    pub fn commit_mib(&self) -> f64 {
        self.median(|r| r.commit)
    }

    /// Interquartile range of physical memory in use.
    pub fn spread_mib(&self) -> f64 {
        let mut values: Vec<f64> = self.readings.iter().map(|r| r.used as f64 / MIB).collect();
        values.sort_by(f64::total_cmp);
        quantile(&values, 0.75) - quantile(&values, 0.25)
    }
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let at = q * (sorted.len() - 1) as f64;
    let (low, high) = (at.floor() as usize, at.ceil() as usize);
    sorted[low] + (sorted[high] - sorted[low]) * at.fract()
}

pub fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    quantile(&values, 0.5)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    WebUsedLess,
    WebUsedMore,
    Inconclusive(&'static str),
}

/// Web minus desktop, in MiB. Negative means the web version used less.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub differences: Vec<f64>,
    pub median: f64,
    /// 95% confidence interval of the median, with enough pairs.
    pub interval: Option<(f64, f64)>,
    pub verdict: Verdict,
}

/// Differences smaller than this are never called a result.
const SMALLEST_CLAIM_MIB: f64 = 50.0;
/// With at least this many pairs the median has a useful 95% interval.
const ENOUGH_FOR_INTERVAL: usize = 6;

/// A 95% confidence interval for the median, from the sorted values alone. It
/// assumes nothing about how the noise is distributed. `None` with too few values.
pub fn median_interval(values: &[f64]) -> Option<(f64, f64)> {
    let n = values.len();
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    // Drop `cut` values from each end while the chance that the true median lies
    // outside, which follows a fair coin tossed n times, stays within 5%.
    let (mut cut, mut ways, mut below) = (0, 1.0, 1.0);
    if 2.0 * below / 2f64.powi(n as i32) > 0.05 {
        return None;
    }
    loop {
        ways *= (n - cut) as f64 / (cut + 1) as f64;
        below += ways;
        if 2.0 * below / 2f64.powi(n as i32) > 0.05 {
            return Some((sorted[cut], sorted[n - 1 - cut]));
        }
        cut += 1;
    }
}

/// `pairs` holds (desktop, web) medians in MiB; `spreads` the variation inside
/// each case. With few pairs, the trials must also lie closer to each other than
/// to zero, because a busy PC can shift by hundreds of MiB between two trials.
pub fn summarize(pairs: &[(f64, f64)], spreads: &[f64]) -> Summary {
    let differences: Vec<f64> = pairs.iter().map(|(desktop, web)| web - desktop).collect();
    let median = median(differences.clone());
    let less = differences.iter().filter(|d| **d < 0.0).count();
    let interval = median_interval(&differences).filter(|_| pairs.len() >= ENOUGH_FOR_INTERVAL);
    let side = if median < 0.0 { Verdict::WebUsedLess } else { Verdict::WebUsedMore };
    let within = Verdict::Inconclusive("the difference is within normal variation");
    let verdict = if pairs.len() < 3 {
        Verdict::Inconclusive("fewer than three valid paired trials")
    } else if let Some((low, high)) = interval {
        if high < -SMALLEST_CLAIM_MIB || low > SMALLEST_CLAIM_MIB {
            side
        } else {
            within
        }
    } else if less != 0 && less != differences.len() {
        Verdict::Inconclusive("the trials disagree about which version used less")
    } else {
        let largest = |values: &[f64]| values.iter().copied().fold(f64::MIN, f64::max);
        let range = largest(&differences) - differences.iter().copied().fold(f64::MAX, f64::min);
        if median.abs() <= SMALLEST_CLAIM_MIB.max(largest(spreads)).max(range) {
            within
        } else {
            side
        }
    };
    Summary { differences, median, interval, verdict }
}

fn cpu_times() -> io::Result<(u64, u64)> {
    let mut t = [FILETIME::default(); 3];
    let [idle, kernel, user] = &mut t;
    // SAFETY: all three outputs are live.
    if unsafe { GetSystemTimes(idle, kernel, user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    // Kernel time includes idle time.
    Ok((ticks(t[0]), ticks(t[1]) + ticks(t[2])))
}

/// Questions and progress, supplied by the command line.
pub trait Ui {
    fn say(&mut self, text: &str);
    /// Waits for the user. `None` means they chose to stop.
    fn yes(&mut self, question: &str) -> Option<bool>;
}

struct State {
    desktop_copies: usize,
    browser_running: bool,
    browser_ws: Option<u64>,
    positron_ws: u64,
}

fn look(app: &WebApp, browser: &Browser) -> io::Result<State> {
    let scan: Scan = scan::run()?;
    let positron = |name: &str| {
        name.eq_ignore_ascii_case("positron.exe") || name.eq_ignore_ascii_case("positron-tray.exe")
    };
    let mut state = State {
        desktop_copies: 0,
        browser_running: is_running(&scan.processes, browser.id),
        browser_ws: None,
        positron_ws: scan
            .processes
            .iter()
            .filter(|p| positron(&p.name))
            .filter_map(|p| p.private_ws)
            .sum(),
    };
    for group in &scan.groups {
        if app.matches(group) {
            state.desktop_copies += group.instances.max(1);
        }
        let is_browser =
            group.path.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&browser.path));
        if is_browser && group.unmeasured == 0 {
            state.browser_ws = Some(group.private_ws);
        }
    }
    Ok(state)
}

/// Asks until the machine is ready for the case. `None` means the user stopped.
fn prepare(
    app: &WebApp,
    browser: &Browser,
    case: Case,
    ui: &mut dyn Ui,
) -> io::Result<Option<Vec<String>>> {
    let (name, web) = (&app.name, browser.id.name());
    let steps = match case {
        Case::Desktop => format!(
            "Open the {name} desktop app and do your task there.\n  Close its web version, but \
             keep {web} open with your usual tabs."
        ),
        Case::Web => format!(
            "Quit the {name} desktop app completely, including its icon near the clock.\n  Open \
             {} once in {web} and do the same task there.",
            app.url.as_str()
        ),
    };
    ui.say(&format!("  {steps}"));
    loop {
        match ui.yes("  Is that done, with everything else left as it was?") {
            None => return Ok(None),
            Some(false) => continue,
            Some(true) => {}
        }
        let state = look(app, browser)?;
        let mut problems = Vec::new();
        if !state.browser_running {
            problems.push(format!("{web} is not running"));
        }
        match (case, state.desktop_copies) {
            (Case::Desktop, 0) => {
                problems.push(format!("no {name} desktop process was found"));
            }
            (Case::Desktop, copies) if copies > 1 => {
                problems.push(format!("{copies} copies of {name} are running"));
            }
            (Case::Web, copies) if copies > 0 => problems.push(format!(
                "the {name} desktop app is still running, perhaps in the notification area"
            )),
            _ => {}
        }
        if problems.is_empty() {
            return Ok(Some(problems));
        }
        ui.say(&format!("  Problem: {}.", problems.join("; ")));
        match ui.yes("  Fix it and check again? (No measures anyway and flags the result)") {
            None => return Ok(None),
            Some(true) => {}
            Some(false) => return Ok(Some(problems)),
        }
    }
}

fn measure(
    app: &WebApp,
    browser: &Browser,
    case: Case,
    trial: usize,
    options: &Options,
    mut flags: Vec<String>,
) -> io::Result<CaseResult> {
    sleep(options.settle);
    let (idle_before, total_before) = cpu_times()?;
    let count = options.sample.as_secs().max(1) as usize;
    let mut readings = Vec::with_capacity(count);
    let start = Instant::now();
    for index in 1..=count {
        let due = Duration::from_secs(index as u64);
        sleep(due.saturating_sub(start.elapsed()));
        let physical = memory::physical()?;
        readings.push(Reading {
            used: physical.used(),
            percent: physical.percent(),
            commit: memory::commit()?.total,
        });
    }
    let late = start.elapsed().saturating_sub(options.sample);
    if late > Duration::from_secs(5) {
        flags.push("sampling was interrupted, perhaps by sleep".into());
    }
    let (idle, total) = cpu_times()?;
    let (idle, total) = (idle - idle_before, total - total_before);

    let state = look(app, browser)?;
    let changed = match case {
        Case::Desktop => state.desktop_copies == 0,
        Case::Web => state.desktop_copies > 0,
    };
    if changed && flags.is_empty() {
        flags.push("the desktop app started or stopped during the measurement".into());
    }
    let over = |r: &&Reading| r.percent > f64::from(options.target);
    Ok(CaseResult {
        trial,
        case,
        seconds_above: readings.iter().filter(over).count(),
        cpu_percent: if total == 0 {
            0.0
        } else {
            100.0 * total.saturating_sub(idle) as f64 / total as f64
        },
        readings,
        browser: state.browser_ws,
        positron: state.positron_ws,
        flags,
    })
}

/// Runs every trial. Returns the results and which trials the user confirmed
/// as the same workload. `None` means the user stopped.
#[allow(clippy::type_complexity)]
pub fn run(
    app: &WebApp,
    browser: &Browser,
    options: &Options,
    ui: &mut dyn Ui,
) -> io::Result<Option<(Vec<CaseResult>, Vec<usize>)>> {
    let mut results = Vec::new();
    let mut confirmed = Vec::new();
    for trial in 0..options.trials {
        for (step, case) in order(trial).into_iter().enumerate() {
            ui.say(&format!(
                "\nTrial {} of {}, part {} of 2: {} version",
                trial + 1,
                options.trials,
                step + 1,
                case.label()
            ));
            let Some(flags) = prepare(app, browser, case, ui)? else {
                return Ok(None);
            };
            ui.say(&format!(
                "  Settling for {} s, then measuring for {} s. Keep doing the same task.",
                options.settle.as_secs(),
                options.sample.as_secs()
            ));
            let result = measure(app, browser, case, trial, options, flags)?;
            ui.say(&format!(
                "  Median RAM in use: {:.0} MiB. CPU: {:.1}%.",
                result.used_mib(),
                result.cpu_percent
            ));
            results.push(result);
        }
        match ui.yes("  Was the task the same in both parts, with nothing else changed?") {
            None => return Ok(None),
            Some(true) => confirmed.push(trial),
            Some(false) => {}
        }
    }
    Ok(Some((results, confirmed)))
}

/// Pairs that count: confirmed by the user and free of flags.
pub fn valid_pairs(results: &[CaseResult], confirmed: &[usize]) -> Vec<(CaseResult, CaseResult)> {
    let part = |trial: usize, case: Case| {
        results.iter().find(|r| r.trial == trial && r.case == case && r.flags.is_empty())
    };
    confirmed
        .iter()
        .filter_map(|&t| Some((part(t, Case::Desktop)?.clone(), part(t, Case::Web)?.clone())))
        .collect()
}

pub fn report(
    app: &WebApp,
    browser: &Browser,
    options: &Options,
    results: &[CaseResult],
    confirmed: &[usize],
) -> String {
    let mut out = format!(
        "\n{} desktop compared with web in {}\n\n\
         TRIAL  VERSION   RAM IN USE   VARIATION   ABOVE {}%   CPU     COMMIT      BROWSER   POSITRON\n",
        app.name,
        browser.id.name(),
        options.target
    );
    for r in results {
        let browser = r.browser.map_or("unknown".into(), |b| format!("{:.0} MiB", b as f64 / MIB));
        out += &format!(
            "{:<6} {:<8} {:>8.0} MiB {:>7.0} MiB {:>7} s {:>6.1}% {:>7.0} MiB {:>11} {:>6.1} MiB\n",
            r.trial + 1,
            r.case.label(),
            r.used_mib(),
            r.spread_mib(),
            r.seconds_above,
            r.cpu_percent,
            r.commit_mib(),
            browser,
            r.positron as f64 / MIB
        );
    }
    for r in results {
        for flag in &r.flags {
            out += &format!("Not counted: trial {}, {}: {flag}.\n", r.trial + 1, r.case.label());
        }
    }
    for trial in 0..options.trials {
        if !confirmed.contains(&trial) {
            out += &format!("Not counted: trial {}: the task was not the same.\n", trial + 1);
        }
    }

    let pairs = valid_pairs(results, confirmed);
    let medians: Vec<_> = pairs.iter().map(|(d, w)| (d.used_mib(), w.used_mib())).collect();
    let spreads: Vec<_> =
        pairs.iter().flat_map(|(d, w)| [d.spread_mib(), w.spread_mib()]).collect();
    let summary = summarize(&medians, &spreads);
    if !pairs.is_empty() {
        let list: Vec<String> = summary.differences.iter().map(|d| format!("{d:+.0}")).collect();
        let commit = median(pairs.iter().map(|(d, w)| w.commit_mib() - d.commit_mib()).collect());
        let cpu = median(pairs.iter().map(|(d, w)| w.cpu_percent - d.cpu_percent).collect());
        out += &format!(
            "\nWeb minus desktop, RAM in use across the whole PC: {:+.0} MiB median ({} MiB per trial)\n\
             Web minus desktop, commit charge: {commit:+.0} MiB median\n\
             Web minus desktop, CPU: {cpu:+.1} percentage points\n",
            summary.median,
            list.join(", ")
        );
        if let Some((low, high)) = summary.interval {
            out += &format!("95% interval of that median: {low:+.0} to {high:+.0} MiB\n");
        }
    }
    out += &match &summary.verdict {
        Verdict::WebUsedLess => {
            format!("\nResult: the web version used {:.0} MiB less RAM.\n", -summary.median)
        }
        Verdict::WebUsedMore => format!(
            "\nResult: a regression. The web version used {:.0} MiB more RAM.\n",
            summary.median
        ),
        Verdict::Inconclusive(why) => format!("\nResult: inconclusive, because {why}.\n"),
    };
    out += "This covers your task on this PC today. It is a system-wide difference, not the RAM \
            the desktop app was shown to use.\n";
    if results.iter().any(|r| r.readings.iter().any(|x| x.percent > 90.0)) {
        out += "RAM use passed 90%. Windows was reclaiming memory, which hides part of any \
                difference; the commit figure is the better guide.\n";
    }
    if !options.is_standard() {
        out += "The timing or number of trials was changed, so do not compare this with a \
                standard run.\n";
    }
    out
}

/// Every reading, for people who want to check the arithmetic.
pub fn csv(results: &[CaseResult]) -> String {
    let mut out = String::from("trial,version,second,ram_used_bytes,ram_percent,commit_bytes\n");
    for r in results {
        for (second, reading) in r.readings.iter().enumerate() {
            out += &format!(
                "{},{},{},{},{:.3},{}\n",
                r.trial + 1,
                r.case.label(),
                second + 1,
                reading.used,
                reading.percent,
                reading.commit
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(trial: usize, case: Case, mib: u64, flags: Vec<String>) -> CaseResult {
        let reading = Reading { used: mib << 20, percent: 50.0, commit: mib << 20 };
        CaseResult {
            trial,
            case,
            readings: vec![reading; 5],
            seconds_above: 0,
            cpu_percent: 1.0,
            browser: None,
            positron: 0,
            flags,
        }
    }

    #[test]
    fn medians_and_quantiles() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), 2.5);
        assert_eq!(median(vec![]), 0.0);
    }

    #[test]
    fn order_alternates() {
        assert_eq!(order(0), [Case::Desktop, Case::Web]);
        assert_eq!(order(1), [Case::Web, Case::Desktop]);
        assert_eq!(order(2), order(0));
    }

    #[test]
    fn verdicts_are_signed_and_cautious() {
        let v = |pairs: &[(f64, f64)], spread: f64| summarize(pairs, &[spread]);
        let saving = v(&[(1000.0, 700.0), (1000.0, 750.0), (1000.0, 720.0)], 20.0);
        assert_eq!((saving.median, saving.verdict), (-280.0, Verdict::WebUsedLess));
        let worse = v(&[(700.0, 1000.0), (700.0, 900.0), (700.0, 950.0)], 20.0);
        assert_eq!((worse.median, worse.verdict), (250.0, Verdict::WebUsedMore));
        for (pairs, spread) in [
            (vec![(1000.0, 700.0), (1000.0, 700.0)], 20.0),
            (vec![(1000.0, 700.0), (1000.0, 1100.0), (1000.0, 700.0)], 20.0),
            (vec![(1000.0, 970.0), (1000.0, 975.0), (1000.0, 960.0)], 20.0),
            (vec![(1000.0, 700.0), (1000.0, 750.0), (1000.0, 720.0)], 400.0),
            // All three agree, but they are further apart than their size.
            (vec![(1000.0, 940.0), (1000.0, 800.0), (1000.0, 600.0)], 20.0),
            (vec![], 0.0),
        ] {
            assert!(matches!(v(&pairs, spread).verdict, Verdict::Inconclusive(_)), "{pairs:?}");
        }
    }

    #[test]
    fn the_interval_matches_published_ranks() {
        let ranks = |n: usize| median_interval(&(1..=n).map(|v| v as f64).collect::<Vec<_>>());
        assert_eq!(ranks(5), None);
        assert_eq!(ranks(6), Some((1.0, 6.0)));
        assert_eq!(ranks(9), Some((2.0, 8.0)));
        assert_eq!(ranks(10), Some((2.0, 9.0)));
        assert_eq!(ranks(20), Some((6.0, 15.0)));
    }

    #[test]
    fn many_trials_are_judged_by_the_interval() {
        let judge = |web: [f64; 10]| summarize(&web.map(|w| (1000.0, w)), &[500.0]).verdict;
        // One outlier each way does not hide a steady difference.
        let steady = [1100.0, 700.0, 690.0, 720.0, 650.0, 710.0, 800.0, 640.0, 720.0, 100.0];
        assert_eq!(judge(steady), Verdict::WebUsedLess);
        assert_eq!(judge(steady.map(|w| 2000.0 - w)), Verdict::WebUsedMore);
        let mixed = [1100.0, 700.0, 690.0, 720.0, 1050.0, 710.0, 800.0, 640.0, 720.0, 100.0];
        assert!(matches!(judge(mixed), Verdict::Inconclusive(_)));
    }

    #[test]
    fn unconfirmed_and_flagged_trials_do_not_count() {
        let mut results = Vec::new();
        for trial in 0..3 {
            let flags = if trial == 1 { vec!["2 copies of X are running".into()] } else { vec![] };
            results.push(result(trial, Case::Desktop, 1000, flags));
            results.push(result(trial, Case::Web, 700, vec![]));
        }
        assert_eq!(valid_pairs(&results, &[0, 1, 2]).len(), 2);
        assert_eq!(valid_pairs(&results, &[0]).len(), 1);

        let app = crate::apps::all(&Default::default()).remove(0);
        let browser =
            Browser { id: crate::browser::BrowserId::Chrome, path: r"C:\chrome.exe".into() };
        let text = report(&app, &browser, &Options::standard(75), &results, &[0, 1]);
        assert!(text.contains("Not counted: trial 2, desktop: 2 copies"));
        assert!(text.contains("Not counted: trial 3: the task was not the same"));
        assert!(text.contains("inconclusive, because fewer than three"));
        assert!(!text.contains("used 300 MiB less"));
        assert_eq!(csv(&results).lines().count(), 1 + 6 * 5);
    }
}
