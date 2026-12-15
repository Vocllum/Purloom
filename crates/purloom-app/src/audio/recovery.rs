use super::session::{SessionState, MAX_RENEGOTIATIONS, MAX_REOPENS, REOPEN_INTERVAL_NS};

const PUMP_PANIC_BUDGET: u32 = 3;
const PUMP_PANIC_WINDOW_NS: u64 = 60_000_000_000;

/// Configures attempt limits and retry spacing for startup renegotiation and stream recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecoveryPolicy {
    pub initial_delay_ns: u64,
    pub max_delay_ns: u64,
    pub backoff_multiplier: u32,
    pub max_reopens: u32,
    pub max_renegotiations: u32,
    pub pump_panic_budget: u32,
    pub pump_panic_window_ns: u64,
}

impl Default for RecoveryPolicy {
    fn default() -> Self {
        Self {
            initial_delay_ns: REOPEN_INTERVAL_NS,
            max_delay_ns: REOPEN_INTERVAL_NS,
            backoff_multiplier: 1,
            max_reopens: MAX_REOPENS,
            max_renegotiations: MAX_RENEGOTIATIONS,
            pump_panic_budget: PUMP_PANIC_BUDGET,
            pump_panic_window_ns: PUMP_PANIC_WINDOW_NS,
        }
    }
}

impl RecoveryPolicy {
    pub(crate) fn exponential(initial_delay_ns: u64, max_delay_ns: u64, max_reopens: u32) -> Self {
        Self {
            initial_delay_ns,
            max_delay_ns: max_delay_ns.max(initial_delay_ns),
            backoff_multiplier: 2,
            max_reopens,
            max_renegotiations: MAX_RENEGOTIATIONS,
            pump_panic_budget: PUMP_PANIC_BUDGET,
            pump_panic_window_ns: PUMP_PANIC_WINDOW_NS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttemptOutcome {
    Retry {
        attempt: u32,
    },
    GiveUp {
        allowed: u32,
        next_state: SessionState,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LostOutcome {
    StaySilent,
    Rebuilding,
    NoReopensSilent,
}

/// What the session does after a panic in the audio callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanicOutcome {
    Rebuild { used: u32, budget: u32 },
    Exhausted { budget: u32 },
    NoReopens,
}

/// Deterministic, clock-driven state machine for audio session lifecycle & recovery transitions.
#[derive(Clone, Debug)]
pub(crate) struct RecoveryMachine {
    state: SessionState,
    recovering: bool,
    attempts: u32,
    spacing_ns: u64,
    retry_at: Option<u64>,
    policy: RecoveryPolicy,
    panics: Vec<u64>,
}

impl RecoveryMachine {
    pub(crate) fn new(policy: RecoveryPolicy) -> Self {
        Self {
            state: SessionState::Starting,
            recovering: false,
            attempts: 0,
            spacing_ns: 0,
            retry_at: None,
            policy,
            panics: Vec::new(),
        }
    }

    pub(crate) fn state(&self) -> SessionState {
        self.state
    }

    #[cfg(test)]
    pub(crate) fn retry_at(&self) -> Option<u64> {
        self.retry_at
    }

    pub(crate) fn current_delay_ns(&self) -> u64 {
        self.spacing_ns
    }

    pub(crate) fn set_policy(&mut self, policy: RecoveryPolicy) {
        self.policy = policy;
    }

    pub(crate) fn due(&self, now_ns: u64) -> bool {
        self.retry_at.is_some_and(|at| now_ns >= at)
    }

    pub(crate) fn on_configuration_rebuild(&mut self) {
        self.state = SessionState::Rebuilding;
        self.recovering = false;
        self.attempts = 0;
        self.spacing_ns = 0;
        self.retry_at = None;
        self.assert_invariants();
    }

    pub(crate) fn begin_attempt(&mut self) -> bool {
        self.retry_at = None;
        self.assert_invariants();
        self.recovering
    }

    pub(crate) fn on_open_ok(&mut self) {
        self.state = SessionState::Running;
        self.recovering = false;
        self.attempts = 0;
        self.spacing_ns = 0;
        self.retry_at = None;
        self.assert_invariants();
    }

    pub(crate) fn on_attempt_failed(&mut self, now_ns: u64) -> AttemptOutcome {
        self.attempts = self.attempts.saturating_add(1);
        let allowed = if self.recovering {
            self.policy.max_reopens
        } else {
            1_u32.saturating_add(self.policy.max_renegotiations)
        };
        if self.attempts >= allowed {
            self.retry_at = None;
            self.state = if self.recovering {
                SessionState::Silent
            } else {
                SessionState::Failed
            };
            self.assert_invariants();
            AttemptOutcome::GiveUp {
                allowed,
                next_state: self.state,
            }
        } else {
            let delay = self.spacing_ns;
            self.retry_at = Some(now_ns.saturating_add(delay));
            if self.recovering && self.policy.backoff_multiplier > 1 {
                self.spacing_ns = delay
                    .saturating_mul(u64::from(self.policy.backoff_multiplier))
                    .min(self.policy.max_delay_ns);
            }
            self.assert_invariants();
            AttemptOutcome::Retry {
                attempt: self.attempts,
            }
        }
    }

    pub(crate) fn on_recover(&mut self, now_ns: u64, wait_ns: Option<u64>) -> bool {
        if self.policy.max_reopens == 0 {
            self.state = SessionState::Silent;
            self.recovering = false;
            self.attempts = 0;
            self.spacing_ns = 0;
            self.retry_at = None;
            self.assert_invariants();
            return false;
        }
        let initial_wait = wait_ns.unwrap_or(self.policy.initial_delay_ns);
        self.state = SessionState::Rebuilding;
        self.recovering = true;
        self.attempts = 0;
        self.spacing_ns = if initial_wait == 0 {
            self.policy.initial_delay_ns
        } else {
            self.policy
                .initial_delay_ns
                .saturating_mul(u64::from(self.policy.backoff_multiplier))
                .min(self.policy.max_delay_ns)
        };
        self.retry_at = Some(now_ns.saturating_add(initial_wait));
        self.assert_invariants();
        true
    }

    pub(crate) fn on_lost(&mut self, is_default: bool, now_ns: u64) -> LostOutcome {
        if !is_default {
            self.state = SessionState::Silent;
            self.recovering = false;
            self.attempts = 0;
            self.spacing_ns = 0;
            self.retry_at = None;
            self.assert_invariants();
            LostOutcome::StaySilent
        } else if self.on_recover(now_ns, None) {
            LostOutcome::Rebuilding
        } else {
            LostOutcome::NoReopensSilent
        }
    }

    pub(crate) fn on_faulted(&mut self) {
        self.state = SessionState::Faulted;
        self.recovering = false;
        self.retry_at = None;
        self.assert_invariants();
    }

    pub(crate) fn pump_panic_window_ns(&self) -> u64 {
        self.policy.pump_panic_window_ns
    }

    /// A panic inside the audio callback: rebuild at once while fewer than the budget happened within the window.
    pub(crate) fn on_pump_panic(&mut self, now_ns: u64) -> PanicOutcome {
        let window = self.policy.pump_panic_window_ns;
        self.panics.retain(|&at| now_ns.saturating_sub(at) < window);
        let budget = self.policy.pump_panic_budget;
        if self.panics.len() >= budget as usize {
            self.on_faulted();
            return PanicOutcome::Exhausted { budget };
        }
        if !self.on_recover(now_ns, Some(0)) {
            return PanicOutcome::NoReopens;
        }
        self.panics.push(now_ns);
        PanicOutcome::Rebuild {
            used: u32::try_from(self.panics.len()).unwrap_or(u32::MAX),
            budget,
        }
    }

    pub(crate) fn on_fatal_error(&mut self) -> bool {
        self.retry_at = None;
        self.recovering = false;
        if self.state != SessionState::Failed {
            self.state = SessionState::Failed;
            self.assert_invariants();
            true
        } else {
            self.assert_invariants();
            false
        }
    }

    fn assert_invariants(&self) {
        debug_assert!(
            !matches!(
                self.state,
                SessionState::Faulted | SessionState::Failed | SessionState::Silent
            ) || self.retry_at.is_none(),
            "terminal/silent states must never schedule retry_at: {:?}",
            self.state
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: u64 = REOPEN_INTERVAL_NS;

    #[test]
    fn default_policy_matches_constant_one_second_reopen_spacing() {
        let mut machine = RecoveryMachine::new(RecoveryPolicy::default());
        machine.on_open_ok();
        assert_eq!(machine.state(), SessionState::Running);

        assert_eq!(machine.on_lost(true, 5 * SEC), LostOutcome::Rebuilding);
        assert_eq!(machine.state(), SessionState::Rebuilding);
        assert_eq!(machine.retry_at(), Some(6 * SEC));

        assert!(machine.due(6 * SEC));
        assert!(machine.begin_attempt());
        assert_eq!(
            machine.on_attempt_failed(6 * SEC),
            AttemptOutcome::Retry { attempt: 1 }
        );
        assert_eq!(machine.retry_at(), Some(7 * SEC));

        assert!(machine.begin_attempt());
        assert_eq!(
            machine.on_attempt_failed(7 * SEC),
            AttemptOutcome::Retry { attempt: 2 }
        );
        assert_eq!(machine.retry_at(), Some(8 * SEC));

        assert!(machine.begin_attempt());
        assert_eq!(
            machine.on_attempt_failed(8 * SEC),
            AttemptOutcome::GiveUp {
                allowed: 3,
                next_state: SessionState::Silent
            }
        );
        assert_eq!(machine.state(), SessionState::Silent);
        assert_eq!(machine.retry_at(), None);
    }

    #[test]
    fn exponential_backoff_scales_and_clamps_to_max_delay() {
        let mut machine = RecoveryMachine::new(RecoveryPolicy::exponential(SEC, 4 * SEC, 4));
        machine.on_open_ok();

        assert_eq!(machine.on_lost(true, 0), LostOutcome::Rebuilding);
        assert_eq!(machine.retry_at(), Some(SEC));

        machine.begin_attempt();
        assert_eq!(
            machine.on_attempt_failed(SEC),
            AttemptOutcome::Retry { attempt: 1 }
        );
        assert_eq!(machine.retry_at(), Some(3 * SEC));

        machine.begin_attempt();
        assert_eq!(
            machine.on_attempt_failed(3 * SEC),
            AttemptOutcome::Retry { attempt: 2 }
        );
        assert_eq!(machine.retry_at(), Some(7 * SEC));

        machine.begin_attempt();
        assert_eq!(
            machine.on_attempt_failed(7 * SEC),
            AttemptOutcome::Retry { attempt: 3 }
        );
        assert_eq!(machine.retry_at(), Some(11 * SEC));

        machine.begin_attempt();
        assert_eq!(
            machine.on_attempt_failed(11 * SEC),
            AttemptOutcome::GiveUp {
                allowed: 4,
                next_state: SessionState::Silent
            }
        );
        assert_eq!(machine.retry_at(), None);
    }

    #[test]
    fn zero_reopens_and_chosen_device_lost_never_schedule_retries() {
        let mut m1 = RecoveryMachine::new(RecoveryPolicy::exponential(SEC, 4 * SEC, 0));
        m1.on_open_ok();
        assert_eq!(m1.on_lost(true, 10), LostOutcome::NoReopensSilent);
        assert_eq!(m1.state(), SessionState::Silent);
        assert_eq!(m1.retry_at(), None);

        let mut m2 = RecoveryMachine::new(RecoveryPolicy::default());
        m2.on_open_ok();
        assert_eq!(m2.on_lost(false, 10), LostOutcome::StaySilent);
        assert_eq!(m2.state(), SessionState::Silent);
        assert_eq!(m2.retry_at(), None);
    }

    #[test]
    fn faulted_and_fatal_clear_pending_retries() {
        let mut machine = RecoveryMachine::new(RecoveryPolicy::default());
        machine.on_open_ok();
        machine.on_recover(10, Some(0));
        assert_eq!(machine.retry_at(), Some(10));
        machine.on_faulted();
        assert_eq!(machine.state(), SessionState::Faulted);
        assert_eq!(machine.retry_at(), None);

        let mut machine = RecoveryMachine::new(RecoveryPolicy::default());
        assert!(machine.on_fatal_error());
        assert!(!machine.on_fatal_error());
        assert_eq!(machine.state(), SessionState::Failed);
        assert_eq!(machine.retry_at(), None);
    }

    const WINDOW: u64 = 60 * SEC;

    fn panicked_three_times(machine: &mut RecoveryMachine, at: u64) {
        for used in 1..=3 {
            assert_eq!(
                machine.on_pump_panic(at),
                PanicOutcome::Rebuild { used, budget: 3 }
            );
            assert_eq!(machine.state(), SessionState::Rebuilding);
            assert_eq!(machine.retry_at(), Some(at));
            assert!(machine.begin_attempt());
            machine.on_open_ok();
        }
    }

    #[test]
    fn three_panics_in_one_window_are_rebuilt_and_the_fourth_ends_in_faulted() {
        let mut machine = RecoveryMachine::new(RecoveryPolicy::default());
        machine.on_open_ok();
        panicked_three_times(&mut machine, 100 * SEC);
        assert_eq!(
            machine.on_pump_panic(100 * SEC),
            PanicOutcome::Exhausted { budget: 3 }
        );
        assert_eq!(machine.state(), SessionState::Faulted);
        assert_eq!(machine.retry_at(), None);
    }

    #[test]
    fn a_panic_exactly_one_window_after_the_first_does_not_count_the_first() {
        let mut inside = RecoveryMachine::new(RecoveryPolicy::default());
        inside.on_open_ok();
        panicked_three_times(&mut inside, 10 * SEC);
        assert_eq!(
            inside.on_pump_panic(10 * SEC + WINDOW - 1_000_000),
            PanicOutcome::Exhausted { budget: 3 },
            "59.999 seconds after the three panics they all count"
        );

        let mut edge = RecoveryMachine::new(RecoveryPolicy::default());
        edge.on_open_ok();
        panicked_three_times(&mut edge, 10 * SEC);
        assert_eq!(
            edge.on_pump_panic(10 * SEC + WINDOW),
            PanicOutcome::Rebuild { used: 1, budget: 3 },
            "exactly 60 seconds after them none counts"
        );
    }

    #[test]
    fn panics_spaced_by_more_than_the_window_never_use_up_the_budget() {
        let mut machine = RecoveryMachine::new(RecoveryPolicy::default());
        machine.on_open_ok();
        for round in 0..10_u64 {
            assert_eq!(
                machine.on_pump_panic(round * (WINDOW + SEC)),
                PanicOutcome::Rebuild { used: 1, budget: 3 }
            );
            assert!(machine.begin_attempt());
            machine.on_open_ok();
        }
    }

    #[test]
    fn a_budget_of_zero_ends_in_faulted_at_once_and_no_reopens_ends_in_silent() {
        let mut none = RecoveryMachine::new(RecoveryPolicy {
            pump_panic_budget: 0,
            ..RecoveryPolicy::default()
        });
        none.on_open_ok();
        assert_eq!(
            none.on_pump_panic(5 * SEC),
            PanicOutcome::Exhausted { budget: 0 }
        );
        assert_eq!(none.state(), SessionState::Faulted);

        let mut closed = RecoveryMachine::new(RecoveryPolicy {
            max_reopens: 0,
            ..RecoveryPolicy::default()
        });
        closed.on_open_ok();
        assert_eq!(closed.on_pump_panic(5 * SEC), PanicOutcome::NoReopens);
        assert_eq!(closed.state(), SessionState::Silent);
        assert_eq!(closed.retry_at(), None);
    }
}
