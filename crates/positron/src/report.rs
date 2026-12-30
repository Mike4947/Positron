//! Words and numbers shown to the user, shared by the command line and tray.

use crate::apps::{self, WebApp};
use crate::compress::Answer;
use crate::detect::Kind;
use crate::group::Group;
use crate::memory::{gib, human, Physical, GIB};
use crate::process::Source;
use crate::scan::{electron_share, Scan, COMPRESSION};
use crate::settings::Settings;

/// "RAM 91% · 2.5 GiB above the 75% target"
pub fn headline(physical: &Physical, target: u8) -> String {
    let above = physical.above(target);
    let side = if above > 0 { "above" } else { "below" };
    format!(
        "RAM {:.0}% · {:.1} GiB {side} the {target}% target",
        physical.percent(),
        above.unsigned_abs() as f64 / GIB
    )
}

/// Electron's part of the RAM in use, including when it is minor.
pub fn electron_line(scan: &Scan, target: u8) -> String {
    let share = electron_share(&scan.groups, scan.physical.used());
    if share.apps == 0 {
        return "No Electron apps are running.".into();
    }
    let mut line = format!(
        "{} Electron app{} use{} {} of private RAM, {:.0}% of the RAM in use.",
        share.apps,
        if share.apps == 1 { "" } else { "s" },
        if share.apps == 1 { "s" } else { "" },
        human(share.private_ws),
        share.of_used
    );
    if share.is_minor() {
        line += " That is a minor part.";
    }
    if share.cannot_reach(scan.physical.above(target)) {
        line += " Closing all of them would not reach the target.";
    }
    line
}

/// The same in a few words, for a menu.
pub fn electron_short(scan: &Scan) -> String {
    let share = electron_share(&scan.groups, scan.physical.used());
    if share.apps == 0 {
        return "No Electron apps are running".into();
    }
    format!(
        "Electron: {} app{}, {} ({:.0}% of RAM in use{})",
        share.apps,
        if share.apps == 1 { "" } else { "s" },
        human(share.private_ws),
        share.of_used,
        if share.is_minor() { ", a minor part" } else { "" }
    )
}

/// The largest running app that has a web version, if any.
pub fn best_switch<'a>(scan: &'a Scan, apps: &'a [WebApp]) -> Option<(&'a WebApp, &'a Group)> {
    scan.groups.iter().find_map(|g| apps.iter().find(|a| a.matches(g)).map(|a| (a, g)))
}

/// Short text for a notification. It names one thing the user can do, or says
/// that nothing here can safely help.
pub fn notification(scan: &Scan, settings: &Settings) -> (String, String) {
    let title = headline(&scan.physical, settings.target);
    let apps = apps::all(settings);
    let largest = scan.groups.iter().find(|g| is_user_app(g));
    let text = if let Some((app, group)) = best_switch(scan, &apps) {
        format!(
            "{} uses {} and has a web version. Click to see your options.",
            app.name,
            human(group.private_ws)
        )
    } else if let Some(group) = largest {
        format!(
            "No running app has a web version set up, so Positron cannot help here. The largest \
             app is {} with {}. Click for details.",
            group.name,
            human(group.private_ws)
        )
    } else {
        "Nothing running here can be safely closed to help. Click for details.".into()
    };
    (title, text)
}

/// Shown once, the first time Positron compresses an app by itself.
pub const FIRST_COMPRESSION: &str = "It was minimised and RAM was above your target. It keeps \
    running and opens as usual. Click here and choose Settings to turn this off.";

/// "Compressed Slack 3 min ago"
pub fn compressed_line(name: &str, minutes: u64) -> String {
    match minutes {
        0 => format!("Compressed {name} just now"),
        1..=119 => format!("Compressed {name} {minutes} min ago"),
        _ => format!("Compressed {name} {} h ago", minutes / 60),
    }
}

/// What the user reads after asking to compress apps now.
pub fn compress_text(answers: &[Answer]) -> String {
    let lines = answers.iter().map(|(name, result)| match result {
        Ok(done) => format!(
            "{name}: {} of private RAM before, {} now ({} process{}).",
            human(done.before),
            human(done.after),
            done.processes,
            if done.processes == 1 { "" } else { "es" }
        ),
        Err(reason) => format!("{name}: {reason}."),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The effect on the whole PC, which is what counts.
pub fn available_text(before: u64, after: u64) -> String {
    let change = if after >= before {
        format!("{} more", human(after - before))
    } else {
        format!("{} less", human(before - after))
    };
    format!(
        "The PC now has {change} RAM available than before. Windows keeps a compressed copy, so \
         expect less than the numbers above suggest. Other programs also change it."
    )
}

/// Windows components group by bare name; apps group by their full path.
fn is_user_app(group: &Group) -> bool {
    group.key.contains('\\')
}

/// Suggestions for the listed apps, with apps that share one put on one line.
fn hints(groups: &[Group], apps: &[WebApp]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut unmapped = Vec::new();
    for group in groups {
        if let Some(app) = apps.iter().find(|a| a.matches(group)) {
            lines.push(format!("{} has a web version: positron switch {}", group.name, app.id));
        } else if group.verdict.kind == Kind::Browser {
            lines.push(format!(
                "{}: close tabs you no longer need, or turn on its memory-saving setting",
                group.name
            ));
        } else if group.verdict.kind.is_electron() {
            unmapped.push(group.name.as_str());
        }
    }
    if !unmapped.is_empty() {
        lines.push(format!(
            "{}: if there is a web version, add it with\n    \
             positron map add <name> <https address> <program.exe>",
            unmapped.join(", ")
        ));
    }
    lines
}

/// Part of the apps' memory is compressed or paged out, so their private RAM
/// understates them.
fn compressed(scan: &Scan) -> Option<u64> {
    let store = scan.groups.iter().find(|g| g.key == COMPRESSION)?.private_ws;
    (store > 512 << 20).then_some(store)
}

/// Marks a partial total, or one that includes undocumented figures.
pub fn mark(group: &Group) -> &'static str {
    if group.unmeasured > 0 {
        "≥"
    } else if group.from_system_list > 0 {
        "~"
    } else {
        " "
    }
}

fn kind_label(group: &Group) -> &'static str {
    match group.verdict.kind {
        Kind::Other if group.hosts_webview2 => "Uses WebView2",
        kind => kind.label(),
    }
}

pub fn scan_text(scan: &Scan, settings: &Settings, top: usize) -> String {
    let physical = &scan.physical;
    let mut out = format!("{}\n", headline(physical, settings.target));
    out += &format!("{} of {} in use", gib(physical.used()), gib(physical.total));
    if let Some(commit) = scan.commit {
        out += &format!(" · {} committed of a {} limit", gib(commit.total), gib(commit.limit));
    }
    out += "\n\n  PRIVATE RAM   COMMIT      PROCESSES  APP\n";
    let apps = apps::all(settings);
    for group in scan.groups.iter().take(top) {
        let ram = format!("{}{}", mark(group), human(group.private_ws));
        let label = kind_label(group);
        out += &format!(
            "  {ram:<12}  {:<10}  {:>9}  {}{}\n",
            human(group.private_commit),
            group.members.len(),
            group.name,
            if label.is_empty() { String::new() } else { format!(" [{label}]") }
        );
    }

    out += &format!("\n{}\n", electron_line(scan, settings.target));
    let electron = scan.groups.iter().filter(|g| matches!(g.verdict.kind, Kind::Electron(_)));
    for group in electron {
        let Kind::Electron(confidence) = group.verdict.kind else { continue };
        out += &format!(
            "  {}, {} confidence: {}.",
            group.name,
            confidence.label(),
            group.verdict.reasons.join("; ")
        );
        if group.instances > 1 {
            out += &format!(" {} copies are running.", group.instances);
        }
        out.push('\n');
    }

    if let Some(store) = compressed(scan) {
        out += &format!(
            "\nWindows is holding {} of compressed app memory (Memory Compression). Private RAM \
             leaves that out, so when RAM is tight COMMIT is the better guide to an app's size.\n",
            human(store)
        );
    }

    let listed_groups = &scan.groups[..top.min(scan.groups.len())];
    let hints = hints(listed_groups, &apps);
    if !hints.is_empty() {
        out += "\nWhat you can do\n";
        for hint in hints {
            out += &format!("  {hint}\n");
        }
    } else if physical.above(settings.target) > 0 {
        out += "\nPositron has nothing safe to suggest. Closing apps you no longer need is what \
                frees RAM.\n";
    }

    let attributed: u64 = scan.groups.iter().map(|g| g.private_ws).sum();
    let missing = scan.processes.iter().filter(|p| p.private_ws.is_none()).count();
    let listed = scan.processes.iter().filter(|p| p.source == Source::SystemList).count();
    out += &format!(
        "\nPrivate RAM of all programs: {}{}. The other {} is graphics memory, shared memory, \
         drivers and Windows itself, which no single app owns",
        if missing > 0 { "at least " } else { "" },
        gib(attributed),
        gib(physical.used().saturating_sub(attributed))
    );
    if let Some(commit) = scan.commit {
        out +=
            &format!(". Of that, {} is the kernel's nonpaged pool", human(commit.kernel_nonpaged));
    }
    out += ".\n";
    if listed > 0 {
        out += &format!(
            "~ includes figures from the system process list ({listed} of {} processes), because \
             Windows does not let a normal user open those processes.\n",
            scan.processes.len()
        );
    }
    if missing > 0 {
        out += &format!("≥ is a partial total. {missing} processes could not be measured.\n");
    }
    out
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            c if (c as u32) < 0x20 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn scan_json(scan: &Scan, settings: &Settings, top: usize) -> String {
    let share = electron_share(&scan.groups, scan.physical.used());
    let apps = apps::all(settings);
    let groups: Vec<String> = scan
        .groups
        .iter()
        .take(top)
        .map(|g| {
            let (kind, confidence) = match g.verdict.kind {
                Kind::Electron(c) => ("electron", json_string(c.label())),
                Kind::Browser => ("browser", "null".into()),
                Kind::WebView2 => ("webview2", "null".into()),
                Kind::Cef => ("cef", "null".into()),
                Kind::Other => ("other", "null".into()),
            };
            let reasons: Vec<String> = g.verdict.reasons.iter().map(|r| json_string(r)).collect();
            let app = apps.iter().find(|a| a.matches(g));
            format!(
                "{{\"name\":{},\"path\":{},\"private_ram_bytes\":{},\"private_commit_bytes\":{},\
                 \"processes\":{},\"unmeasured\":{},\"from_system_list\":{},\"copies\":{},\
                 \"kind\":\"{kind}\",\"confidence\":{confidence},\"hosts_webview2\":{},\
                 \"reasons\":[{}],\"web_app\":{}}}",
                json_string(&g.name),
                g.path.as_deref().map_or("null".into(), json_string),
                g.private_ws,
                g.private_commit,
                g.members.len(),
                g.unmeasured,
                g.from_system_list,
                g.instances,
                g.hosts_webview2,
                reasons.join(","),
                app.map_or("null".into(), |a| json_string(&a.id))
            )
        })
        .collect();
    format!(
        "{{\"ram_total_bytes\":{},\"ram_available_bytes\":{},\"ram_used_percent\":{:.2},\
         \"target_percent\":{},\"above_target_bytes\":{},\"commit_bytes\":{},\
         \"processes\":{},\"processes_unmeasured\":{},\
         \"electron\":{{\"apps\":{},\"private_ram_bytes\":{},\"private_commit_bytes\":{},\"percent_of_used\":{:.2},\"minor\":{}}},\
         \"groups\":[{}]}}",
        scan.physical.total,
        scan.physical.available,
        scan.physical.percent(),
        settings.target,
        scan.physical.above(settings.target),
        scan.commit.map_or("null".into(), |c| c.total.to_string()),
        scan.processes.len(),
        scan.processes.iter().filter(|p| p.private_ws.is_none()).count(),
        share.apps,
        share.private_ws,
        share.private_commit,
        share.of_used,
        share.is_minor(),
        groups.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compress::{Compressed, Skip};
    use crate::detect::{Confidence, Verdict};

    const G: u64 = 1 << 30;

    fn group(name: &str, key: &str, mib: u64, kind: Kind) -> Group {
        Group {
            key: key.into(),
            name: name.into(),
            product: name.into(),
            path: Some(key.into()),
            members: vec![],
            private_ws: mib << 20,
            private_commit: mib << 21,
            unmeasured: 0,
            from_system_list: 0,
            verdict: Verdict { kind, reasons: vec!["a reason"] },
            instances: 1,
            hosts_webview2: false,
        }
    }

    fn scan(groups: Vec<Group>) -> Scan {
        Scan {
            physical: Physical { total: 16 * G, available: 2 * G },
            commit: None,
            processes: vec![],
            groups,
        }
    }

    const ELECTRON: Kind = Kind::Electron(Confidence::High);

    #[test]
    fn headline_shows_the_distance_to_the_target() {
        let memory = Physical { total: 16 * G, available: 2 * G };
        assert_eq!(headline(&memory, 75), "RAM 88% · 2.0 GiB above the 75% target");
        assert_eq!(headline(&memory, 95), "RAM 88% · 1.2 GiB below the 95% target");
    }

    #[test]
    fn says_when_electron_is_not_the_cause() {
        let s = scan(vec![
            group("Game", r"c:\g\game.exe", 6000, Kind::Other),
            group("Notes", r"c:\n\notes.exe", 300, ELECTRON),
        ]);
        let line = electron_line(&s, 75);
        assert!(line.contains("minor part") && line.contains("would not reach the target"));
        // Little RAM but a large commit: most of it may be compressed.
        let mut paged = group("Notes", r"c:\n\notes.exe", 300, ELECTRON);
        paged.private_commit = 3 * G;
        let line = electron_line(&scan(vec![paged]), 75);
        assert!(line.contains("minor part") && !line.contains("would not reach"));
        assert_eq!(electron_line(&scan(vec![]), 75), "No Electron apps are running.");
    }

    #[test]
    fn notification_offers_one_action_or_admits_there_is_none() {
        let settings = Settings::default();
        let slack = group("Slack", r"c:\s\slack.exe", 900, ELECTRON);
        let game = group("Game", r"c:\g\game.exe", 6000, Kind::Other);
        let (_, text) = notification(&scan(vec![game.clone(), slack]), &settings);
        assert!(text.starts_with("Slack uses 900 MiB and has a web version."));
        let (_, text) = notification(&scan(vec![game]), &settings);
        assert!(text.contains("cannot help") && text.contains("Game with 5.9 GiB"));
        let system = group("Memory Compression", "memory compression", 3000, Kind::Other);
        let (title, text) = notification(&scan(vec![system]), &settings);
        assert!(text.starts_with("Nothing running here"));
        // Limits of the Windows notification structure, with its terminator.
        assert!(title.encode_utf16().count() < 64 && text.encode_utf16().count() < 256);
    }

    #[test]
    fn compressing_is_described_without_claiming_the_difference_as_saved() {
        let done =
            Compressed { name: "Slack".into(), processes: 6, before: 800 << 20, after: 60 << 20 };
        let answers = [("Slack".into(), Ok(done)), ("Notes".into(), Err(Skip::Open))];
        assert_eq!(
            compress_text(&answers),
            "Slack: 800 MiB of private RAM before, 60 MiB now (6 processes).\n\
             Notes: left alone, because one of its windows is open."
        );
        assert!(available_text(G, 3 * G / 2).starts_with("The PC now has 512 MiB more RAM"));
        assert!(available_text(G, G / 2).starts_with("The PC now has 512 MiB less RAM"));
        assert_eq!(compressed_line("Slack", 0), "Compressed Slack just now");
        assert_eq!(compressed_line("Slack", 119), "Compressed Slack 119 min ago");
        assert_eq!(compressed_line("Slack", 120), "Compressed Slack 2 h ago");
        // Limits of the Windows notification structure, with its terminator.
        assert!(FIRST_COMPRESSION.encode_utf16().count() < 256);
    }

    #[test]
    fn partial_totals_are_marked() {
        let mut g = group("Protected", r"c:\p\p.exe", 100, Kind::Other);
        assert_eq!(mark(&g), " ");
        g.from_system_list = 1;
        assert_eq!(mark(&g), "~");
        g.unmeasured = 1;
        assert_eq!(mark(&g), "≥");
    }

    #[test]
    fn json_text_is_escaped() {
        assert_eq!(json_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }
}
