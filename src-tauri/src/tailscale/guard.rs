//! Pure exit-node guard state machine + observation helper.
//!
//! Rules (approved plan):
//! - exit-node active while bypass runs -> pause bypass, remember to resume;
//! - exit-node active while bypass is stopped -> never start it;
//! - cannot read status -> keep the current pause, never resume blindly;
//! - exit-node gone for 2 stable polls (or tailscaled/service down >30 s) ->
//!   resume only if we were the ones who paused it.

use std::time::{Duration, Instant};

use super::cli::{self, CliErrorKind};
use super::types::ExitGuardView;

pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const SERVICE_DOWN_GRACE: Duration = Duration::from_secs(30);
pub const STABLE_INACTIVE_TICKS: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitObservation {
    Active,
    Inactive,
    /// Service/tailscaled not reachable or CLI absent: may clear after grace.
    ServiceDown,
    /// Any other error: pause state is left untouched indefinitely.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardAction {
    None,
    PauseForExitNode,
    ResumeAfterExitNode,
}

#[derive(Debug, Clone)]
pub struct ExitGuardMachine {
    exit_node_active: bool,
    paused: bool,
    resume_pending: bool,
    inactive_streak: u8,
    /// A UI-driven pause waits until status confirms the exit node.
    manual_unconfirmed: bool,
    manual_unconfirmed_ticks: u8,
    service_down_since: Option<Instant>,
    last_error: Option<String>,
}

impl Default for ExitGuardMachine {
    fn default() -> Self {
        Self {
            exit_node_active: false,
            paused: false,
            resume_pending: false,
            inactive_streak: 0,
            manual_unconfirmed: false,
            manual_unconfirmed_ticks: 0,
            service_down_since: None,
            last_error: None,
        }
    }
}

impl ExitGuardMachine {
    /// True while user/app starts must be refused because an exit node is
    /// active or the guard is holding a paused engine.
    pub fn blocks_start(&self) -> bool {
        self.exit_node_active || self.paused || self.resume_pending
    }

    pub fn snapshot(&self) -> ExitGuardView {
        ExitGuardView {
            exit_node_active: self.exit_node_active,
            paused: self.paused,
            resume_pending: self.resume_pending,
            last_error: self.last_error.clone(),
        }
    }

    pub fn record_error(&mut self, error: Option<String>) {
        self.last_error = error;
    }

    /// Clears the pause after a successful automatic resume.
    pub fn on_resumed(&mut self) {
        self.paused = false;
        self.resume_pending = false;
        self.manual_unconfirmed = false;
        self.manual_unconfirmed_ticks = 0;
        self.last_error = None;
    }

    /// Called by our own UI before switching an exit node on, when the bypass
    /// was actually running. Takes ownership of the pause so removing the
    /// exit node later resumes the bypass.
    pub fn arm_manual_pause(&mut self) {
        self.exit_node_active = true;
        self.paused = true;
        self.resume_pending = true;
        self.manual_unconfirmed = true;
        self.manual_unconfirmed_ticks = 0;
        self.inactive_streak = 0;
        self.service_down_since = None;
    }

    /// Rolls back [`arm_manual_pause`] if the CLI call failed.
    /// Returns true when the bypass should be started again.
    pub fn cancel_manual_pause(&mut self) -> bool {
        if self.manual_unconfirmed && self.paused && self.resume_pending {
            self.paused = false;
            self.resume_pending = false;
            self.exit_node_active = false;
            self.manual_unconfirmed = false;
            self.manual_unconfirmed_ticks = 0;
            true
        } else {
            false
        }
    }

    /// A user stop cancels a pending automatic resume: we must not start the
    /// bypass behind the user's back after they explicitly stopped it.
    pub fn clear_resume_on_user_stop(&mut self) {
        self.paused = false;
        self.resume_pending = false;
        self.manual_unconfirmed = false;
        self.manual_unconfirmed_ticks = 0;
    }

    /// Restores a pause persisted before a service restart: the next poll
    /// re-reads the real exit-node state, and the pending resume survives.
    pub fn restore_pending(&mut self) {
        self.exit_node_active = true;
        self.paused = true;
        self.resume_pending = true;
        self.manual_unconfirmed = false;
        self.manual_unconfirmed_ticks = 0;
        self.inactive_streak = 0;
        self.service_down_since = None;
    }

    pub fn on_tick(
        &mut self,
        observation: ExitObservation,
        engine_running: bool,
        now: Instant,
    ) -> GuardAction {
        match observation {
            ExitObservation::Active => {
                self.inactive_streak = 0;
                self.manual_unconfirmed = false;
                self.manual_unconfirmed_ticks = 0;
                self.service_down_since = None;
                self.exit_node_active = true;
                if !engine_running {
                    return GuardAction::None;
                }
                // Pause once; if the previous stop failed and the engine is
                // somehow still running, retry on the next tick.
                if !self.paused {
                    self.paused = true;
                }
                self.resume_pending = true;
                GuardAction::PauseForExitNode
            }
            ExitObservation::Inactive => {
                if self.manual_unconfirmed {
                    // tailscale set --exit-node can take a few seconds to
                    // appear in status; do not treat that stale Inactive as
                    // removal of the exit node we just selected.
                    self.manual_unconfirmed_ticks = self.manual_unconfirmed_ticks.saturating_add(1);
                    if self.manual_unconfirmed_ticks < 10 {
                        return GuardAction::None;
                    }
                    self.manual_unconfirmed = false;
                }
                self.service_down_since = None;
                self.inactive_streak = self.inactive_streak.saturating_add(1);
                if self.inactive_streak < STABLE_INACTIVE_TICKS {
                    return GuardAction::None;
                }
                self.exit_node_active = false;
                if self.resume_pending && !engine_running {
                    // Keep the pending pause until the start actually succeeds:
                    // the worker calls `on_resumed` after a successful resume,
                    // so a transient start error is retried on the next tick.
                    return GuardAction::ResumeAfterExitNode;
                }
                self.paused = false;
                self.resume_pending = false;
                GuardAction::None
            }
            ExitObservation::ServiceDown => {
                self.inactive_streak = 0;
                self.manual_unconfirmed = false;
                self.manual_unconfirmed_ticks = 0;
                let since = *self.service_down_since.get_or_insert(now);
                if now.saturating_duration_since(since) < SERVICE_DOWN_GRACE {
                    return GuardAction::None;
                }
                // Tailscale has been unavailable long enough: the exit node
                // cannot be in effect, so release the guard and resume once.
                self.exit_node_active = false;
                if self.resume_pending && !engine_running {
                    return GuardAction::ResumeAfterExitNode;
                }
                self.paused = false;
                self.resume_pending = false;
                GuardAction::None
            }
            ExitObservation::Error => {
                // Unknown state: do not change pause/resume flags, and reset
                // the service-down grace timer (it requires a continuous
                // "service down" signal, not intermittent errors).
                self.inactive_streak = 0;
                self.service_down_since = None;
                GuardAction::None
            }
        }
    }
}

pub async fn observe_exit_node() -> (ExitObservation, Option<String>) {
    match cli::status_json().await {
        Ok(status) => {
            let obs = if status.exit_node_active() {
                ExitObservation::Active
            } else {
                ExitObservation::Inactive
            };
            (obs, None)
        }
        Err(err) => {
            let obs = match err.kind {
                CliErrorKind::NotInstalled if !cli::is_installed() => return (ExitObservation::ServiceDown,None),
                CliErrorKind::NotInstalled | CliErrorKind::ServiceDown => {
                    ExitObservation::ServiceDown
                }
                CliErrorKind::Failed => ExitObservation::Error,
            };
            (obs, Some(err.message))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test] fn confirmed_pause_is_not_rolled_back(){let mut m=ExitGuardMachine::default();m.on_tick(ExitObservation::Active,true,Instant::now());assert!(!m.cancel_manual_pause());assert!(m.blocks_start());}
    use super::*;

    fn tick(m: &mut ExitGuardMachine, obs: ExitObservation, running: bool, ms: u64) -> GuardAction {
        m.on_tick(obs, running, Instant::now() + Duration::from_millis(ms))
    }

    #[test]
    fn active_exit_node_pauses_running_engine_and_resumes_after_two_inactive() {
        let mut m = ExitGuardMachine::default();
        assert_eq!(tick(&mut m, ExitObservation::Active, true, 0), GuardAction::PauseForExitNode);
        assert!(m.blocks_start());
        assert!(m.snapshot().resume_pending);
        // Stable active ticks do not issue repeated stops.
        assert_eq!(tick(&mut m, ExitObservation::Active, false, 2000), GuardAction::None);
        // One inactive poll is not enough.
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 4000), GuardAction::None);
        assert!(m.blocks_start());
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 6000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
        assert!(!m.blocks_start());
    }

    #[test]
    fn failed_resume_keeps_pending_and_retries() {
        let mut m = ExitGuardMachine::default();
        tick(&mut m, ExitObservation::Active, true, 0);
        tick(&mut m, ExitObservation::Inactive, false, 2000);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 4000), GuardAction::ResumeAfterExitNode);
        // Start failure: still pending and retried on the next poll.
        assert!(m.blocks_start());
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 6000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
        assert!(!m.blocks_start());
    }

    #[test]
    fn manual_pause_waits_for_exit_node_confirmation() {
        let mut m = ExitGuardMachine::default();
        m.arm_manual_pause();
        // Stale Inactive polls right after tailscale set must not resume.
        for i in 1..=9u64 {
            assert_eq!(tick(&mut m, ExitObservation::Inactive, false, i * 2000), GuardAction::None);
        }
        assert!(m.snapshot().resume_pending);
        // Grace expires: now two stable Inactive polls are required.
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 20_000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 22_000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
        assert!(!m.blocks_start());
    }

    #[test]
    fn active_exit_node_while_stopped_never_starts_or_resumes() {
        let mut m = ExitGuardMachine::default();
        assert_eq!(tick(&mut m, ExitObservation::Active, false, 0), GuardAction::None);
        assert!(m.blocks_start());
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 2000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 4000), GuardAction::None);
        assert!(!m.blocks_start());
    }

    #[test]
    fn error_keeps_pause_and_blocks_resume() {
        let mut m = ExitGuardMachine::default();
        assert_eq!(tick(&mut m, ExitObservation::Active, true, 0), GuardAction::PauseForExitNode);
        for ms in [2000, 4000, 6000, 60_000] {
            assert_eq!(tick(&mut m, ExitObservation::Error, false, ms), GuardAction::None);
        }
        assert!(m.snapshot().paused);
        assert!(m.snapshot().resume_pending);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 62_000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 64_000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
    }

    #[test]
    fn active_after_inactive_streak_resets_stability() {
        let mut m = ExitGuardMachine::default();
        tick(&mut m, ExitObservation::Active, true, 0);
        tick(&mut m, ExitObservation::Inactive, false, 2000);
        assert_eq!(tick(&mut m, ExitObservation::Active, false, 4000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 6000), GuardAction::None);
        assert!(m.snapshot().resume_pending);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 8000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
    }

    #[test]
    fn service_down_resumes_only_after_thirty_seconds() {
        let mut m = ExitGuardMachine::default();
        tick(&mut m, ExitObservation::Active, true, 0);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 2000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 20_000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 31_999), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 32_001), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
    }

    #[test]
    fn error_between_service_down_polls_resets_grace_timer() {
        let mut m = ExitGuardMachine::default();
        tick(&mut m, ExitObservation::Active, true, 0);
        tick(&mut m, ExitObservation::ServiceDown, false, 2000);
        tick(&mut m, ExitObservation::Error, false, 10_000);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 20_000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 35_000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::ServiceDown, false, 50_001), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
    }

    #[test]
    fn manual_pause_arms_resume_and_cancel_rolls_back() {
        let mut m = ExitGuardMachine::default();
        m.arm_manual_pause();
        assert!(m.blocks_start());
        tick(&mut m, ExitObservation::Active, false, 0);
        tick(&mut m, ExitObservation::Inactive, false, 2000);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 4000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();

        let mut m = ExitGuardMachine::default();
        m.arm_manual_pause();
        assert!(m.cancel_manual_pause());
        assert!(!m.blocks_start());
        assert!(!m.cancel_manual_pause());
    }

    #[test]
    fn restored_pause_survives_a_service_restart() {
        let mut m = ExitGuardMachine::default();
        m.restore_pending();
        assert!(m.blocks_start());
        assert_eq!(tick(&mut m, ExitObservation::Active, false, 2000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 4000), GuardAction::None);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 6000), GuardAction::ResumeAfterExitNode);
        m.on_resumed();
        assert!(!m.blocks_start());
    }

    #[test]
    fn user_stop_while_paused_cancels_pending_resume() {
        let mut m = ExitGuardMachine::default();
        tick(&mut m, ExitObservation::Active, true, 0);
        m.clear_resume_on_user_stop();
        tick(&mut m, ExitObservation::Inactive, false, 2000);
        assert_eq!(tick(&mut m, ExitObservation::Inactive, false, 4000), GuardAction::None);
        assert!(!m.snapshot().paused);
    }
}

