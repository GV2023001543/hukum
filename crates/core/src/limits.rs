//! Limits for one task: 20 actions and 5 minutes. Time spent waiting for
//! the user does not count.

use std::time::{Duration, Instant};

use crate::types::{Error, Result};

pub const MAX_ACTIONS: u32 = 20;
pub const MAX_TIME: Duration = Duration::from_secs(5 * 60);

#[derive(Debug)]
pub struct Budget {
    actions: u32,
    used: Duration,
    /// `None` while waiting for the user.
    running_since: Option<Instant>,
}

impl Budget {
    pub fn start(now: Instant) -> Self {
        Self {
            actions: 0,
            used: Duration::ZERO,
            running_since: Some(now),
        }
    }

    pub fn wait_for_user(&mut self, now: Instant) {
        if let Some(since) = self.running_since.take() {
            self.used += now.saturating_duration_since(since);
        }
    }

    pub fn go_on(&mut self, now: Instant) {
        self.running_since.get_or_insert(now);
    }

    pub fn used(&self, now: Instant) -> Duration {
        self.used
            + self
                .running_since
                .map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    pub fn check_time(&self, now: Instant) -> Result<()> {
        if self.used(now) < MAX_TIME {
            return Ok(());
        }
        Err(Error::failed(
            "the task took longer than 5 minutes, so I stopped. Try a smaller step.",
        ))
    }

    pub fn actions(&self) -> u32 {
        self.actions
    }

    pub fn is_used_up(&self, now: Instant) -> bool {
        self.actions >= MAX_ACTIONS || self.used(now) >= MAX_TIME
    }

    /// Call right before every action.
    pub fn spend_action(&mut self, now: Instant) -> Result<()> {
        self.check_time(now)?;
        if self.actions >= MAX_ACTIONS {
            return Err(Error::failed(
                "the task needed more than 20 actions, so I stopped. Try a smaller step.",
            ));
        }
        self.actions += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_twenty_first_action_is_refused() {
        let now = Instant::now();
        let mut budget = Budget::start(now);
        for _ in 0..20 {
            budget.spend_action(now).unwrap();
        }
        assert!(budget.spend_action(now).is_err());
    }

    #[test]
    fn five_minutes_is_the_end() {
        let now = Instant::now();
        let mut budget = Budget::start(now);
        assert!(budget.spend_action(now + Duration::from_secs(299)).is_ok());
        assert!(budget.spend_action(now + Duration::from_secs(300)).is_err());
    }

    #[test]
    fn waiting_for_the_user_is_free() {
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let mut budget = Budget::start(now);
        budget.wait_for_user(at(10));
        budget.wait_for_user(at(20));
        budget.go_on(at(1000));
        budget.go_on(at(1010));
        assert_eq!(budget.used(at(1020)), Duration::from_secs(30));
        assert!(budget.check_time(at(1289)).is_ok());
        assert!(budget.check_time(at(1290)).is_err());
    }
}
