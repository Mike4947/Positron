//! Turns a flat process list into apps, counting every process exactly once.

use std::collections::{HashMap, HashSet};

use crate::detect::{classify, Kind, Verdict};
use crate::evidence::{file_name, folder, Evidence};
use crate::process::{Process, Source};

#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub product: String,
    /// Executable that gives the group its identity.
    pub path: Option<String>,
    /// Indexes into the process list.
    pub members: Vec<usize>,
    pub private_ws: u64,
    pub private_commit: u64,
    /// Members whose private working set could not be read.
    pub unmeasured: usize,
    /// Members read from the system process list instead of the documented API.
    pub from_system_list: usize,
    pub verdict: Verdict,
    /// Separately started copies of the app.
    pub instances: usize,
    pub hosts_webview2: bool,
}

/// Shells and launchers start other people's apps, so nothing they start is
/// attributed to them.
const LAUNCHERS: &[&str] = &[
    "explorer.exe",
    "services.exe",
    "svchost.exe",
    "sihost.exe",
    "taskhostw.exe",
    "userinit.exe",
    "winlogon.exe",
    "wininit.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "conhost.exe",
    "openconsole.exe",
    "windowsterminal.exe",
    "wsl.exe",
    "bash.exe",
];

fn is_launcher(process: &Process) -> bool {
    LAUNCHERS.iter().any(|name| process.name.eq_ignore_ascii_case(name))
}

/// Identity of an executable. Squirrel installs each version in its own
/// `app-1.2.3` folder, and two versions can run during an update.
fn key_of(process: &Process, windows_dir: &str) -> String {
    let Some(path) = &process.path else {
        return process.name.to_lowercase();
    };
    let path = path.to_lowercase();
    if in_folder(&path, windows_dir) {
        return file_name(&path).to_string();
    }
    let parts: Vec<&str> = path
        .split('\\')
        .map(|part| match part.strip_prefix("app-") {
            Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => "app-*",
            _ => part,
        })
        .collect();
    parts.join("\\")
}

fn in_folder(path: &str, dir: &str) -> bool {
    dir.len() > 3
        && path.len() > dir.len()
        && path.as_bytes()[dir.len()] == b'\\'
        && path.get(..dir.len()).is_some_and(|start| start.eq_ignore_ascii_case(dir))
}

/// The parent, if it is still the process that started this one. A PID can be
/// reused, and then the "parent" is younger than its child.
pub fn parent_index(
    processes: &[Process],
    by_pid: &HashMap<u32, usize>,
    child: usize,
) -> Option<usize> {
    let parent = *by_pid.get(&processes[child].parent)?;
    let older = processes[parent].created? <= processes[child].created?;
    (older && parent != child).then_some(parent)
}

pub fn index_by_pid(processes: &[Process]) -> HashMap<u32, usize> {
    processes.iter().enumerate().map(|(i, p)| (p.pid, i)).collect()
}

/// Whether a child process is part of the app that started it, although it
/// runs a different executable.
fn belongs_to_parent(
    child: &Process,
    child_facts: &Evidence,
    parent: &Process,
    parent_facts: &Evidence,
    windows_dir: &str,
) -> bool {
    if is_launcher(parent) {
        return false;
    }
    if matches!(classify(child_facts).kind, Kind::WebView2 | Kind::Cef) {
        // Embedded browser engines do the work of the app that hosts them.
        return true;
    }
    let (Some(child_path), Some(parent_path)) = (&child.path, &parent.path) else {
        return false;
    };
    let home = folder(parent_path);
    if !in_folder(child_path, home)
        || in_folder(parent_path, windows_dir)
        // A Steam library lives inside Steam's folder but holds separate apps.
        || child_path.to_lowercase().contains("\\steamapps\\")
    {
        return false;
    }
    // An Electron app's bundled tools, or another program of the same product.
    classify(parent_facts).kind.is_electron()
        || (!child_facts.company.is_empty() && child_facts.company == parent_facts.company)
}

/// Groups processes. `facts` returns the evidence for an executable path and is
/// called once per distinct path.
pub fn build(
    processes: &[Process],
    windows_dir: &str,
    mut facts: impl FnMut(&str) -> Evidence,
) -> Vec<Group> {
    let mut evidence: HashMap<&str, Evidence> = HashMap::new();
    for path in processes.iter().filter_map(|p| p.path.as_deref()) {
        evidence.entry(path).or_insert_with(|| facts(path));
    }
    let nothing = Evidence::default();
    let facts_of = |p: &Process| p.path.as_deref().map_or(&nothing, |path| &evidence[path]);

    let by_pid = index_by_pid(processes);
    let keys: Vec<String> = processes.iter().map(|p| key_of(p, windows_dir)).collect();

    // Oldest first, so a parent is always settled before its children.
    let mut order: Vec<usize> = (0..processes.len()).collect();
    order.sort_by_key(|&i| (processes[i].created, processes[i].pid));
    let mut owner: Vec<usize> = (0..processes.len()).collect();
    let mut joined = vec![false; processes.len()];
    for &child in &order {
        let Some(parent) = parent_index(processes, &by_pid, child) else {
            continue;
        };
        let (c, p) = (&processes[child], &processes[parent]);
        if keys[child] == keys[parent]
            || belongs_to_parent(c, facts_of(c), p, facts_of(p), windows_dir)
        {
            owner[child] = owner[parent];
            joined[child] = true;
        }
    }

    let mut members: HashMap<&str, Vec<usize>> = HashMap::new();
    for &index in &order {
        members.entry(&keys[owner[index]]).or_default().push(index);
    }

    let mut groups: Vec<Group> = members
        .into_iter()
        .map(|(key, members)| {
            // Prefer a member that is the app itself over a hosted helper.
            let main = members.iter().copied().find(|&i| keys[i] == key).unwrap_or(members[0]);
            let facts = facts_of(&processes[main]);
            let sum = |value: fn(&Process) -> Option<u64>| {
                members.iter().filter_map(|&i| value(&processes[i])).sum::<u64>()
            };
            let count = |test: fn(&Process) -> bool| {
                members.iter().filter(|&&i| test(&processes[i])).count()
            };
            // Helpers left behind by one ended process are one copy, not many.
            let mut copies = HashSet::new();
            for &i in members.iter().filter(|&&i| !joined[i]) {
                match parent_index(processes, &by_pid, i) {
                    Some(_) => copies.insert((processes[i].pid, true)),
                    None => copies.insert((processes[i].parent, false)),
                };
            }
            Group {
                key: key.to_string(),
                name: display_name(&processes[main], facts),
                product: facts.product.clone(),
                path: processes[main].path.clone(),
                private_ws: sum(|p| p.private_ws),
                private_commit: sum(|p| p.private_commit),
                unmeasured: count(|p| p.private_ws.is_none()),
                from_system_list: count(|p| p.source == Source::SystemList),
                verdict: classify(facts),
                instances: copies.len(),
                hosts_webview2: classify(facts).kind != Kind::WebView2
                    && members
                        .iter()
                        .any(|&i| classify(facts_of(&processes[i])).kind == Kind::WebView2),
                members,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        (b.private_ws, b.private_commit, &a.key).cmp(&(a.private_ws, a.private_commit, &b.key))
    });
    groups
}

fn display_name(process: &Process, facts: &Evidence) -> String {
    let short = |text: &&String| (1..=40).contains(&text.chars().count());
    [&facts.description, &facts.product].into_iter().find(short).cloned().unwrap_or_else(|| {
        let name = crate::win::sanitize(&process.name);
        name.strip_suffix(".exe").map(str::to_string).unwrap_or(name)
    })
}

/// Live processes started from this app, directly or through others, that are
/// not part of it: terminals, builds, language tools. Closing the app may end them.
pub fn started_by<'a>(processes: &'a [Process], group: &Group) -> Vec<&'a Process> {
    let by_pid = index_by_pid(processes);
    let members: HashSet<usize> = group.members.iter().copied().collect();
    (0..processes.len())
        .filter(|index| !members.contains(index))
        .filter(|&index| {
            let mut current = index;
            // Creation times only move back along the chain; the cap is a guard.
            for _ in 0..64 {
                match parent_index(processes, &by_pid, current) {
                    Some(parent) if members.contains(&parent) => return true,
                    Some(parent) => current = parent,
                    None => return false,
                }
            }
            false
        })
        .map(|index| &processes[index])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Confidence;
    use crate::pe::Exports;

    const WINDOWS: &str = r"C:\Windows";
    const CODE: &str = r"C:\Apps\Code\Code.exe";
    const M: u64 = 1 << 20;

    fn process(pid: u32, parent: u32, created: u64, path: &str, mib: u64) -> Process {
        Process {
            pid,
            parent,
            created: Some(created),
            name: file_name(path).to_string(),
            path: Some(path.to_string()),
            private_ws: Some(mib * M),
            private_commit: Some(mib * 2 * M),
            source: Source::Documented,
        }
    }

    fn facts(path: &str) -> Evidence {
        let file = file_name(path).to_lowercase();
        let mut e = Evidence { file: file.clone(), ..Default::default() };
        match file.as_str() {
            "code.exe" | "slack.exe" => {
                e.product = file.trim_end_matches(".exe").into();
                e.exports = Some(Exports { module: Some("electron.exe".into()), node: true });
                e.app_archive = true;
                e.chromium = true;
            }
            "steam.exe" | "steamwebhelper.exe" | "valvegame.exe" => {
                e.company = "Valve Corporation".into();
                e.cef = file == "steamwebhelper.exe";
            }
            _ => {}
        }
        e
    }

    fn groups(processes: &[Process]) -> Vec<Group> {
        let groups = build(processes, WINDOWS, facts);
        let mut seen: Vec<usize> = groups.iter().flat_map(|g| g.members.clone()).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..processes.len()).collect::<Vec<_>>(), "each process counts once");
        groups
    }

    fn find<'a>(groups: &'a [Group], key: &str) -> &'a Group {
        groups.iter().find(|g| g.key == key).unwrap_or_else(|| panic!("no group {key}"))
    }

    #[test]
    fn electron_helpers_and_bundled_tools_join_but_terminals_and_builds_do_not() {
        let list = [
            process(1, 0, 1, r"C:\Windows\explorer.exe", 50),
            process(10, 1, 10, CODE, 100),
            process(11, 10, 11, CODE, 200),
            process(12, 11, 12, r"C:\Apps\Code\resources\app\rg.exe", 5),
            process(13, 11, 13, r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", 70),
            process(14, 13, 14, r"C:\Rust\cargo.exe", 900),
        ];
        let result = groups(&list);
        let code = find(&result, &CODE.to_lowercase());
        assert_eq!(code.private_ws, 305 * M);
        assert_eq!((code.members.len(), code.instances), (3, 1));
        assert_eq!(code.verdict.kind, Kind::Electron(Confidence::High));
        assert_eq!(result[0].key, r"c:\rust\cargo.exe");
        let started: Vec<u32> = started_by(&list, code).iter().map(|p| p.pid).collect();
        assert_eq!(started, [13, 14]);
    }

    #[test]
    fn a_reused_parent_pid_is_not_a_parent() {
        let list = [
            // PID 10 now belongs to a newer process than its supposed child.
            process(10, 0, 500, CODE, 100),
            process(20, 10, 100, r"C:\Apps\Code\resources\app\rg.exe", 5),
        ];
        let result = groups(&list);
        assert_eq!(result.len(), 2);
        assert!(started_by(&list, find(&result, &CODE.to_lowercase())).is_empty());
    }

    #[test]
    fn unknown_creation_times_are_never_trusted_as_links() {
        let mut list = [
            process(10, 0, 1, CODE, 100),
            process(11, 10, 2, r"C:\Apps\Code\resources\app\rg.exe", 5),
        ];
        list[1].created = None;
        assert_eq!(groups(&list).len(), 2);
    }

    #[test]
    fn webview2_belongs_to_its_host_and_does_not_make_it_electron() {
        let webview = r"C:\EdgeWebView\Application\1.0\msedgewebview2.exe";
        let list = [
            process(1, 0, 1, r"C:\Windows\explorer.exe", 50),
            process(10, 1, 10, r"C:\Apps\Mail\mail.exe", 40),
            process(11, 10, 11, webview, 100),
            process(12, 11, 12, webview, 200),
            process(20, 1, 20, r"C:\Apps\Notes\notes.exe", 10),
            process(21, 20, 21, webview, 300),
            process(31, 1, 31, webview, 7),
        ];
        let result = groups(&list);
        let mail = find(&result, r"c:\apps\mail\mail.exe");
        assert_eq!(mail.private_ws, 340 * M);
        assert!(mail.hosts_webview2 && !mail.verdict.kind.is_electron());
        assert_eq!(find(&result, r"c:\apps\notes\notes.exe").private_ws, 310 * M);
        // Started by the shell: the host is unknown, and Explorer is not charged.
        assert_eq!(find(&result, &webview.to_lowercase()).private_ws, 7 * M);
        assert_eq!(find(&result, "explorer.exe").private_ws, 50 * M);
    }

    #[test]
    fn games_in_a_steam_library_are_separate_from_steam() {
        let steam = r"C:\Steam\steam.exe";
        let list = [
            process(10, 0, 10, steam, 100),
            process(11, 10, 11, r"C:\Steam\bin\cef\steamwebhelper.exe", 200),
            process(12, 10, 12, r"C:\Steam\steamapps\common\Game\game.exe", 3000),
            process(13, 10, 13, r"C:\Steam\steamapps\common\Own\valvegame.exe", 2000),
        ];
        let result = groups(&list);
        assert_eq!(find(&result, &steam.to_lowercase()).private_ws, 300 * M);
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn duplicate_copies_are_counted_but_orphaned_helpers_are_one_copy() {
        let shell = process(1, 0, 1, r"C:\Windows\explorer.exe", 50);
        let twice = [shell.clone(), process(10, 1, 10, CODE, 1), process(20, 1, 20, CODE, 1)];
        assert_eq!(find(&groups(&twice), &CODE.to_lowercase()).instances, 2);
        let orphans = [shell, process(11, 99, 10, CODE, 1), process(12, 99, 20, CODE, 1)];
        assert_eq!(find(&groups(&orphans), &CODE.to_lowercase()).instances, 1);
    }

    #[test]
    fn two_versions_during_an_update_are_one_app() {
        let list = [
            process(10, 0, 10, r"C:\U\slack\app-4.1.0\slack.exe", 1),
            process(20, 0, 20, r"C:\U\slack\app-4.2.0\slack.exe", 2),
        ];
        let result = groups(&list);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].key, r"c:\u\slack\app-*\slack.exe");
    }

    #[test]
    fn missing_counters_are_marked_not_guessed() {
        let mut list = [process(10, 0, 1, CODE, 100), process(11, 10, 2, CODE, 0)];
        list[1].private_ws = None;
        list[1].source = Source::Missing;
        let result = groups(&list);
        assert_eq!((result[0].private_ws, result[0].unmeasured), (100 * M, 1));
    }

    #[test]
    fn system_processes_without_a_path_join_their_named_group() {
        let mut list = [
            process(10, 1, 1, r"C:\Windows\System32\svchost.exe", 5),
            process(11, 1, 2, r"C:\Windows\System32\svchost.exe", 6),
        ];
        list[1].path = None;
        assert_eq!(groups(&list).len(), 1);
    }

    #[test]
    fn folder_matching_respects_boundaries() {
        assert!(in_folder(r"C:\Apps\Code\x\y.exe", r"c:\apps\code"));
        assert!(!in_folder(r"C:\Apps\Code2\y.exe", r"C:\Apps\Code"));
        assert!(!in_folder(r"C:\a.exe", "C:"));
        assert!(!in_folder(r"C:\Ünï\a.exe", r"C:\Un"));
    }
}
