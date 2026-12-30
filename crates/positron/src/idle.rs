//! Decides when an app has been out of sight long enough to compress it.

use std::collections::HashMap;

use crate::watch::STALE_MS;

/// How long every window of an app must have been minimised or hidden. This is
/// the wait that docs/results.md measured. After a longer one, a PC that is
/// short of RAM has often done most of the work itself.
pub const AWAY_MS: u64 = 5 * 60_000;
/// How long to leave an app alone that was busy when its time came.
const RETRY_MS: u64 = 10 * 60_000;

/// How long an app must be seen before it counts as used again. A pop-up that
/// an app draws for its own notification is gone sooner.
const USED_MS: u64 = 30_000;

#[derive(Clone, Copy, Debug)]
struct Away {
    /// Out of sight without a break since then.
    since: u64,
    /// It was busy, so ask no earlier than this.
    not_before: u64,
    /// Compressed, or found unsuitable. Nothing more happens until the user
    /// has used the app again.
    settled: bool,
    /// Since when it has been in sight again.
    seen_since: Option<u64>,
}

/// Follows processes whose windows are all out of sight. All times are
/// milliseconds from a clock that keeps running during sleep.
#[derive(Clone, Debug, Default)]
pub struct Idle {
    away: HashMap<u32, Away>,
    last_sample: Option<u64>,
}

impl Idle {
    /// Starts every wait again, after sleep or a pause. What was already
    /// compressed stays settled.
    pub fn reset(&mut self) {
        self.last_sample = None;
    }

    /// Records which processes are out of sight now and returns the ones that
    /// have been for long enough, each time until they are answered.
    pub fn sample(&mut self, now: u64, away: &[u32]) -> Vec<u32> {
        let continuous = self.last_sample.is_some_and(|last| now.saturating_sub(last) <= STALE_MS);
        self.last_sample = Some(now);
        self.away.retain(|pid, app| {
            if away.contains(pid) {
                return true;
            }
            let since = *app.seen_since.get_or_insert(now);
            now.saturating_sub(since) < USED_MS
        });
        for &pid in away {
            let new = Away { since: now, not_before: now, settled: false, seen_since: None };
            let app = self.away.entry(pid).or_insert(new);
            // Even a glimpse starts the wait again.
            if app.seen_since.take().is_some() || !continuous {
                app.since = now;
            }
        }
        self.list(|app| {
            app.seen_since.is_none() && now >= app.since + AWAY_MS && now >= app.not_before
        })
    }

    /// The processes that are out of sight, but not for long enough yet.
    pub fn waiting(&self, now: u64) -> Vec<u32> {
        self.list(|app| now < app.since + AWAY_MS)
    }

    fn list(&self, wanted: impl Fn(&Away) -> bool) -> Vec<u32> {
        let mut pids: Vec<u32> = self
            .away
            .iter()
            .filter(|(_, app)| !app.settled && wanted(app))
            .map(|(&pid, _)| pid)
            .collect();
        pids.sort_unstable();
        pids
    }

    /// The app needs nothing more until it has been used again.
    pub fn settle(&mut self, pid: u32) {
        if let Some(app) = self.away.get_mut(&pid) {
            app.settled = true;
        }
    }

    /// The app was in use in some other way. Look again later.
    pub fn postpone(&mut self, pid: u32, now: u64) {
        if let Some(app) = self.away.get_mut(&pid) {
            app.not_before = now + RETRY_MS;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1000;
    const MIN: u64 = 60 * S;
    const HOUR: u64 = 60 * MIN;

    /// Samples every ten seconds and returns the first time each PID was due.
    fn feed(idle: &mut Idle, from: u64, to: u64, away: &[u32]) -> Vec<(u32, u64)> {
        let mut first: Vec<(u32, u64)> = Vec::new();
        for now in (from..=to).step_by(10_000) {
            for pid in idle.sample(now, away) {
                if first.iter().all(|f| f.0 != pid) {
                    first.push((pid, now));
                }
            }
        }
        first
    }

    #[test]
    fn due_after_five_minutes_out_of_sight() {
        let mut idle = Idle::default();
        assert_eq!(feed(&mut idle, 0, 30 * MIN, &[7]), [(7, 5 * MIN)]);
    }

    #[test]
    fn a_look_at_the_app_starts_the_wait_again() {
        let mut idle = Idle::default();
        assert!(feed(&mut idle, 0, 4 * MIN, &[7]).is_empty());
        idle.sample(4 * MIN + 10 * S, &[]);
        let back = 4 * MIN + 20 * S;
        assert_eq!(feed(&mut idle, back, 30 * MIN, &[7]), [(7, back + 5 * MIN)]);
    }

    #[test]
    fn a_settled_app_is_left_alone_until_it_is_used_again() {
        let mut idle = Idle::default();
        feed(&mut idle, 0, 10 * MIN, &[7]);
        idle.settle(7);
        let day = 24 * 60 * MIN;
        assert!(feed(&mut idle, 10 * MIN + 10 * S, day, &[7]).is_empty());
        // Its own pop-up shows for a moment. That is not the user coming back.
        idle.sample(day + 10 * S, &[]);
        idle.sample(day + 20 * S, &[]);
        assert!(feed(&mut idle, day + 30 * S, 2 * day, &[7]).is_empty());
        feed(&mut idle, 2 * day + 10 * S, 2 * day + 40 * S, &[]);
        assert_eq!(feed(&mut idle, 2 * day + 50 * S, 3 * day, &[7]).len(), 1);
    }

    #[test]
    fn an_app_that_is_in_sight_is_never_due() {
        let mut idle = Idle::default();
        feed(&mut idle, 0, 10 * MIN, &[7]);
        assert!(idle.sample(10 * MIN + 10 * S, &[]).is_empty());
    }

    #[test]
    fn those_still_waiting_are_known() {
        let mut idle = Idle::default();
        feed(&mut idle, 0, 3 * MIN, &[7]);
        assert_eq!(feed(&mut idle, 3 * MIN + 10 * S, 5 * MIN, &[7, 8]), [(7, 5 * MIN)]);
        assert_eq!(idle.waiting(5 * MIN), [8]);
        // Being asked to come back later is not the same as waiting. Otherwise two
        // copies of an app could hold each other up for ever.
        idle.postpone(7, 5 * MIN);
        assert_eq!(feed(&mut idle, 5 * MIN + 10 * S, 9 * MIN, &[7, 8]), [(8, 8 * MIN + 10 * S)]);
        assert!(idle.waiting(9 * MIN).is_empty());
    }

    #[test]
    fn a_busy_app_is_asked_again_ten_minutes_later() {
        let mut idle = Idle::default();
        feed(&mut idle, 0, 10 * MIN, &[7]);
        idle.postpone(7, 10 * MIN);
        assert_eq!(feed(&mut idle, 10 * MIN + 10 * S, HOUR, &[7]), [(7, 20 * MIN)]);
    }

    #[test]
    fn sleep_does_not_count_as_time_away_or_undo_what_was_done() {
        let mut idle = Idle::default();
        feed(&mut idle, 0, 4 * MIN, &[7]);
        let wake = 8 * HOUR;
        assert_eq!(feed(&mut idle, wake, wake + HOUR, &[7]), [(7, wake + 5 * MIN)]);
        idle.settle(7);
        idle.reset();
        assert!(feed(&mut idle, wake + HOUR + 10 * S, wake + 3 * HOUR, &[7]).is_empty());
    }

    #[test]
    fn apps_are_followed_separately_and_forgotten_when_they_end() {
        let mut idle = Idle::default();
        feed(&mut idle, 0, 3 * MIN, &[7]);
        let due = feed(&mut idle, 3 * MIN + 10 * S, 16 * MIN, &[7, 8]);
        assert_eq!(due, [(7, 5 * MIN), (8, 8 * MIN + 10 * S)]);
        feed(&mut idle, 16 * MIN + 10 * S, 17 * MIN, &[]);
        assert!(idle.away.is_empty());
        // Answers about a process that has gone are ignored.
        idle.settle(7);
        idle.postpone(8, 0);
        assert!(idle.away.is_empty());
    }
}
