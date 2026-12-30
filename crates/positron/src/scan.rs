//! One scan of the whole system. Nothing is kept between scans.

use std::io;

use crate::evidence;
use crate::group::{self, Group};
use crate::memory::{self, Commit, Physical};
use crate::process::{self, Process};

/// Key of the group in which Windows stores compressed pages.
pub const COMPRESSION: &str = "memory compression";

pub struct Scan {
    pub physical: Physical,
    pub commit: Option<Commit>,
    pub processes: Vec<Process>,
    /// Largest private working set first.
    pub groups: Vec<Group>,
}

pub fn windows_dir() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
}

pub fn run() -> io::Result<Scan> {
    let physical = memory::physical()?;
    let processes = process::snapshot()?;
    let groups = group::build(&processes, &windows_dir(), evidence::gather);
    Ok(Scan { physical, commit: memory::commit().ok(), processes, groups })
}

/// Electron's part of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElectronShare {
    pub apps: usize,
    pub private_ws: u64,
    pub private_commit: u64,
    /// Percent of the physical memory in use.
    pub of_used: f64,
}

impl ElectronShare {
    pub fn is_minor(&self) -> bool {
        self.of_used < 10.0
    }

    /// Even with every Electron app closed, usage would stay above the target.
    ///
    /// Judged by commit, not by private RAM: Windows may have compressed much of
    /// an app, and closing the app frees those compressed pages as well.
    pub fn cannot_reach(&self, above_target: i64) -> bool {
        above_target > 0 && (self.private_commit as i64) < above_target
    }
}

pub fn electron_share(groups: &[Group], used: u64) -> ElectronShare {
    let electron = groups.iter().filter(|g| g.verdict.kind.is_electron());
    let (apps, private_ws, private_commit) =
        electron.fold((0, 0, 0), |t, g| (t.0 + 1, t.1 + g.private_ws, t.2 + g.private_commit));
    ElectronShare {
        apps,
        private_ws,
        private_commit,
        of_used: if used == 0 { 0.0 } else { 100.0 * private_ws as f64 / used as f64 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minor_contribution_and_reachability_are_separate_questions() {
        let share = ElectronShare { apps: 2, private_ws: 500, private_commit: 2000, of_used: 5.0 };
        assert!(share.is_minor());
        assert!(share.cannot_reach(2100));
        assert!(!share.cannot_reach(600), "compressed pages could make up the difference");
        assert!(!share.cannot_reach(-100), "already below the target");
    }

    #[test]
    fn live_scan_counts_every_process_once() {
        let scan = run().unwrap();
        let mut seen: Vec<usize> =
            scan.groups.iter().flat_map(|g| g.members.iter().copied()).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..scan.processes.len()).collect::<Vec<_>>());
        let total: u64 = scan.groups.iter().map(|g| g.private_ws).sum();
        assert!(total > 0 && total < scan.physical.total);
    }
}
