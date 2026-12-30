//! Decides when a high reading deserves a notification.

/// Time between samples.
pub const INTERVAL_MS: u64 = 10_000;
/// How long usage must stay above the target.
const SUSTAINED_MS: u64 = 30_000;
/// Minimum time between notifications.
const COOLDOWN_MS: u64 = 10 * 60_000;
/// Usage must fall this far below the target before the next notification.
pub const REARM_MARGIN: u8 = 5;
/// A longer gap means the PC slept or the app was paused.
pub const STALE_MS: u64 = 3 * INTERVAL_MS;

/// All times are milliseconds from a clock that keeps running during sleep.
#[derive(Clone, Debug)]
pub struct Watch {
    target: f64,
    above_since: Option<u64>,
    last_sample: Option<u64>,
    last_notice: Option<u64>,
    fell_below: bool,
}

impl Watch {
    pub fn new(target: u8) -> Self {
        Self {
            target: f64::from(target),
            above_since: None,
            last_sample: None,
            last_notice: None,
            fell_below: false,
        }
    }

    /// Forgets the current run of high readings, after sleep or a pause.
    pub fn reset(&mut self) {
        self.above_since = None;
        self.last_sample = None;
    }

    /// Records a reading. Returns true when it is time to scan and notify once.
    pub fn sample(&mut self, now: u64, percent: f64) -> bool {
        if self.last_sample.is_some_and(|last| now.saturating_sub(last) > STALE_MS) {
            self.above_since = None;
        }
        self.last_sample = Some(now);

        if percent < self.target - f64::from(REARM_MARGIN) {
            self.fell_below = true;
        }
        if percent <= self.target {
            self.above_since = None;
            return false;
        }
        let since = *self.above_since.get_or_insert(now);
        let armed = self
            .last_notice
            .is_none_or(|last| self.fell_below && now.saturating_sub(last) >= COOLDOWN_MS);
        if now.saturating_sub(since) >= SUSTAINED_MS && armed {
            self.last_notice = Some(now);
            self.fell_below = false;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1000;
    const MIN: u64 = 60 * S;

    /// Feeds one reading every ten seconds and returns the times of notifications.
    fn feed(watch: &mut Watch, from: u64, to: u64, percent: f64) -> Vec<u64> {
        (from..=to).step_by(10_000).filter(|&t| watch.sample(t, percent)).collect()
    }

    #[test]
    fn notifies_once_after_thirty_continuous_seconds() {
        let mut w = Watch::new(75);
        assert_eq!(feed(&mut w, 0, 60 * MIN, 80.0), [30 * S]);
    }

    #[test]
    fn exactly_the_target_is_not_above_it() {
        let mut w = Watch::new(75);
        assert!(feed(&mut w, 0, 10 * MIN, 75.0).is_empty());
    }

    #[test]
    fn a_dip_restarts_the_thirty_seconds() {
        let mut w = Watch::new(75);
        assert!(feed(&mut w, 0, 20 * S, 80.0).is_empty());
        assert!(!w.sample(30 * S, 74.0));
        assert_eq!(feed(&mut w, 40 * S, 90 * S, 80.0), [70 * S]);
    }

    #[test]
    fn needs_both_a_fall_below_seventy_and_ten_minutes() {
        let mut w = Watch::new(75);
        assert_eq!(feed(&mut w, 0, 30 * S, 80.0), [30 * S]);
        // Between 70 and 75 is not low enough to rearm.
        feed(&mut w, 40 * S, 20 * MIN, 71.0);
        assert!(feed(&mut w, 20 * MIN, 25 * MIN, 80.0).is_empty());
        // Low enough, but only once the cooldown has passed as well.
        let mut w = Watch::new(75);
        assert_eq!(feed(&mut w, 0, 30 * S, 80.0), [30 * S]);
        feed(&mut w, 40 * S, 60 * S, 69.0);
        assert_eq!(feed(&mut w, 70 * S, 20 * MIN, 80.0), [30 * S + 10 * MIN]);
    }

    #[test]
    fn sleep_does_not_count_as_time_above_the_target() {
        let mut w = Watch::new(75);
        feed(&mut w, 0, 20 * S, 80.0);
        // Eight hours asleep, then one high reading.
        let wake = 8 * 60 * MIN;
        assert!(!w.sample(wake, 90.0));
        assert_eq!(feed(&mut w, wake + 10 * S, wake + MIN, 90.0), [wake + 30 * S]);
        let mut w = Watch::new(75);
        feed(&mut w, 0, 20 * S, 80.0);
        w.reset();
        assert!(!w.sample(30 * S, 80.0));
    }

    #[test]
    fn a_slightly_late_timer_is_not_sleep() {
        let mut w = Watch::new(75);
        assert!(!w.sample(0, 80.0));
        assert!(!w.sample(12 * S, 80.0));
        assert!(!w.sample(24 * S, 80.0));
        assert!(w.sample(36 * S, 80.0));
    }

    #[test]
    fn the_target_is_configurable() {
        let mut w = Watch::new(90);
        assert!(feed(&mut w, 0, 5 * MIN, 89.0).is_empty());
        assert_eq!(feed(&mut w, 6 * MIN, 7 * MIN, 91.0), [6 * MIN + 30 * S]);
    }
}
