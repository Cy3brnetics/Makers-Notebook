//! The phases of a self-upgrade as a pure state machine: [`step`] takes the
//! current state and what just happened, and returns the next state and what
//! to do. It starts no process and touches no file; [`crate::engine`] does.
//!
//! ```text
//! upgrade:   Idle ─Start→ Saving ─→ Building ─→ SelfTest ─→ Staged ─Switch→ Switching ─→ Watching ─→ Finished(Switched)
//!                           │          │            │          │               │            │
//!                           │          └────────────┴──────────┴───────────────┴────────────┴─→ Restoring ─→ Finished(why)
//!                           └─→ Finished (nothing was changed yet)
//! roll back: Idle ─Rollback→ Swapping ─→ Switching ─→ Watching ─→ Finished(Switched)   (failure: swap back)
//! ```
//!
//! From `Building` on, the files on disk may be the new build, so every way
//! out that is not a successful switch goes through `Restoring`, which puts
//! the saved build back. `Staged` waits for the app: it saves unsaved work
//! (the same flush as on window close) and then sends `Switch`.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Nothing happened yet in this session.
    Idle,
    /// Copying the running build to `previous/`.
    Saving,
    /// Running the build commands.
    Building,
    /// The new binary runs its self-test as a child.
    SelfTest,
    /// Self-test passed; waiting for the app to save unsaved work and switch.
    Staged,
    /// Roll back: exchanging the build on disk with the saved one.
    Swapping,
    /// Starting the new instance.
    Switching,
    /// The new instance runs; waiting for it to report healthy.
    Watching,
    /// Putting the saved build back on disk.
    Restoring,
    /// Over; see the outcome.
    Finished,
}

impl Phase {
    /// True while an upgrade or rollback is under way.
    pub fn busy(self) -> bool {
        !matches!(self, Phase::Idle | Phase::Finished)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The new instance is healthy; this process should exit now.
    Switched,
    /// The build produced the binaries that are already running.
    Unchanged,
    /// The running build could not be saved; nothing was built.
    SaveFailed,
    BuildFailed,
    SelfTestFailed,
    SelfTestTimedOut,
    /// The new instance could not be started.
    LaunchFailed,
    /// The new instance did not report healthy in time (or exited, or said it is not).
    Unhealthy,
    Cancelled,
    /// Roll back: there was no saved build to go back to, or it could not be put in place.
    RollbackFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Rebuild, self-test and switch.
    #[default]
    Upgrade,
    /// Switch to the saved previous build.
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct State {
    pub phase: Phase,
    pub mode: Mode,
    /// Set when `phase` is `Finished`.
    pub outcome: Option<Outcome>,
    /// The reason for the outcome, in words.
    pub detail: Option<String>,
    /// After a failure: `Some(true)` when the saved build is back on disk,
    /// `Some(false)` when putting it back failed, `None` when nothing had to be restored.
    pub restored: Option<bool>,
    /// What `Restoring` will report when it is done.
    #[serde(skip)]
    pending: Option<Outcome>,
}

impl Default for State {
    fn default() -> Self {
        State { phase: Phase::Idle, mode: Mode::Upgrade, outcome: None, detail: None, restored: None, pending: None }
    }
}

impl State {
    pub fn busy(&self) -> bool {
        self.phase.busy()
    }

    fn at(&self, phase: Phase) -> State {
        State { phase, ..self.clone() }
    }

    fn finished(&self, outcome: Outcome, detail: Option<String>, restored: Option<bool>) -> State {
        State { phase: Phase::Finished, mode: self.mode, outcome: Some(outcome), detail, restored, pending: None }
    }

    /// Leave through `Restoring`, remembering why.
    fn failing(&self, outcome: Outcome, detail: Option<String>) -> State {
        State { phase: Phase::Restoring, mode: self.mode, outcome: None, detail, restored: None, pending: Some(outcome) }
    }
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The user confirmed "Rebuild and restart".
    Start,
    /// The user confirmed "Roll back to previous build".
    Rollback,
    Saved,
    SaveFailed(String),
    /// Every build command succeeded. `changed`: the binaries differ from the running ones.
    Built { changed: bool },
    BuildFailed(String),
    SelfTestPassed,
    SelfTestFailed(String),
    SelfTestTimedOut,
    /// Unsaved work is flushed; go.
    Switch,
    Swapped,
    SwapFailed(String),
    Launched,
    LaunchFailed(String),
    Healthy,
    Unhealthy(String),
    /// The user pressed Cancel.
    Cancel,
    Restored,
    RestoreFailed(String),
}

/// What to do next. Each effect that runs something ends in one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Copy the running build to `previous/` → `Saved` | `SaveFailed` | `Cancel`.
    SavePrevious,
    /// Run the build commands → `Built` | `BuildFailed` | `Cancel`.
    Build,
    /// Run the new binary's self-test → `SelfTestPassed` | `SelfTestFailed` | `SelfTestTimedOut` | `Cancel`.
    SelfTest,
    /// Exchange the build on disk with the saved one → `Swapped` | `SwapFailed`.
    Swap,
    /// Start the new instance, detached → `Launched` | `LaunchFailed`.
    Launch,
    /// Wait for the new instance's health report → `Healthy` | `Unhealthy` | `Cancel`.
    Watch,
    /// Stop the new instance. No event.
    KillNew,
    /// Put the saved build back on disk → `Restored` | `RestoreFailed`.
    Restore,
    /// Roll back failed: exchange the builds again → `Restored` | `RestoreFailed`.
    SwapBack,
    /// The new instance took over: this process exits. No event.
    ExitOld,
}

/// An event that makes no sense in the current phase (for example `Start`
/// while an upgrade is running).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Illegal {
    pub phase: Phase,
    pub event: Event,
}

impl std::fmt::Display for Illegal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.event, self.phase.busy()) {
            (Event::Start | Event::Rollback, true) => write!(f, "an upgrade is already in progress ({:?})", self.phase),
            (Event::Switch, _) => write!(f, "there is no tested build waiting to be switched to"),
            (Event::Cancel, false) => write!(f, "no upgrade is in progress"),
            _ => write!(f, "{:?} cannot happen while {:?}", self.event, self.phase),
        }
    }
}

/// The transition function.
pub fn step(s: &State, event: Event) -> Result<(State, Vec<Effect>), Illegal> {
    use Effect as X;
    use Event as E;
    use Phase as P;
    let undo = |s: &State| if s.mode == Mode::Rollback { X::SwapBack } else { X::Restore };
    Ok(match (s.phase, event) {
        (P::Idle | P::Finished, E::Start) => (State { phase: P::Saving, ..State::default() }, vec![X::SavePrevious]),
        (P::Idle | P::Finished, E::Rollback) => (State { phase: P::Swapping, mode: Mode::Rollback, ..State::default() }, vec![X::Swap]),

        // Nothing on disk has changed yet: leave directly.
        (P::Saving, E::Saved) => (s.at(P::Building), vec![X::Build]),
        (P::Saving, E::SaveFailed(why)) => (s.finished(Outcome::SaveFailed, Some(why), None), vec![]),
        (P::Saving, E::Cancel) => (s.finished(Outcome::Cancelled, None, None), vec![]),

        (P::Building, E::Built { changed: true }) => (s.at(P::SelfTest), vec![X::SelfTest]),
        (P::Building, E::Built { changed: false }) => (s.finished(Outcome::Unchanged, None, None), vec![]),
        // A failed or stopped build may have replaced some of the binaries already.
        (P::Building, E::BuildFailed(why)) => (s.failing(Outcome::BuildFailed, Some(why)), vec![X::Restore]),
        (P::Building, E::Cancel) => (s.failing(Outcome::Cancelled, None), vec![X::Restore]),

        (P::SelfTest, E::SelfTestPassed) => (s.at(P::Staged), vec![]),
        (P::SelfTest, E::SelfTestFailed(why)) => (s.failing(Outcome::SelfTestFailed, Some(why)), vec![X::Restore]),
        (P::SelfTest, E::SelfTestTimedOut) => (s.failing(Outcome::SelfTestTimedOut, None), vec![X::Restore]),
        (P::SelfTest, E::Cancel) => (s.failing(Outcome::Cancelled, None), vec![X::Restore]),

        (P::Staged, E::Switch) => (s.at(P::Switching), vec![X::Launch]),
        (P::Staged, E::Cancel) => (s.failing(Outcome::Cancelled, None), vec![X::Restore]),

        (P::Swapping, E::Swapped) => (s.at(P::Switching), vec![X::Launch]),
        (P::Swapping, E::SwapFailed(why)) => (s.finished(Outcome::RollbackFailed, Some(why), None), vec![]),

        (P::Switching, E::Launched) => (s.at(P::Watching), vec![X::Watch]),
        (P::Switching, E::LaunchFailed(why)) => (s.failing(Outcome::LaunchFailed, Some(why)), vec![undo(s)]),

        (P::Watching, E::Healthy) => (s.finished(Outcome::Switched, None, None), vec![X::ExitOld]),
        (P::Watching, E::Unhealthy(why)) => (s.failing(Outcome::Unhealthy, Some(why)), vec![X::KillNew, undo(s)]),
        (P::Watching, E::Cancel) => (s.failing(Outcome::Cancelled, None), vec![X::KillNew, undo(s)]),

        (P::Restoring, E::Restored) => (s.finished(s.pending.unwrap_or(Outcome::Cancelled), s.detail.clone(), Some(true)), vec![]),
        (P::Restoring, E::RestoreFailed(why)) => {
            let detail = match &s.detail {
                Some(d) => format!("{d}; and the saved build could not be put back: {why}"),
                None => format!("the saved build could not be put back: {why}"),
            };
            (s.finished(s.pending.unwrap_or(Outcome::Cancelled), Some(detail), Some(false)), vec![])
        }

        (phase, event) => return Err(Illegal { phase, event }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect as X;
    use Event as E;
    use Phase as P;

    /// Feed events one after another; panics on an illegal one.
    fn run(events: &[Event]) -> (State, Vec<Vec<Effect>>) {
        let mut s = State::default();
        let mut fx = Vec::new();
        for e in events {
            let (next, effects) = step(&s, e.clone()).unwrap_or_else(|i| panic!("{i}"));
            s = next;
            fx.push(effects);
        }
        (s, fx)
    }

    fn why() -> String {
        "why".to_string()
    }

    #[test]
    fn the_happy_path_ends_with_the_old_process_exiting() {
        let (s, fx) = run(&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed]);
        assert_eq!(s.phase, P::Staged);
        assert_eq!(fx, [vec![X::SavePrevious], vec![X::Build], vec![X::SelfTest], vec![]], "nothing is launched before the app says Switch");
        let (s2, fx) = step(&s, E::Switch).unwrap();
        assert_eq!((s2.phase, fx), (P::Switching, vec![X::Launch]));
        let (s3, fx) = step(&s2, E::Launched).unwrap();
        assert_eq!((s3.phase, fx), (P::Watching, vec![X::Watch]));
        let (s4, fx) = step(&s3, E::Healthy).unwrap();
        assert_eq!((s4.phase, s4.outcome, s4.restored, fx), (P::Finished, Some(Outcome::Switched), None, vec![X::ExitOld]));
    }

    #[test]
    fn a_failed_build_restores_and_never_launches() {
        let (s, fx) = run(&[E::Start, E::Saved, E::BuildFailed(why())]);
        assert_eq!((s.phase, fx.last().unwrap().as_slice()), (P::Restoring, [X::Restore].as_slice()));
        let (s, fx) = step(&s, E::Restored).unwrap();
        assert_eq!((s.phase, s.outcome, s.restored, s.detail.as_deref(), fx), (P::Finished, Some(Outcome::BuildFailed), Some(true), Some("why"), vec![]));
    }

    #[test]
    fn a_failed_or_slow_self_test_restores_and_never_launches() {
        for (event, outcome) in [(E::SelfTestFailed(why()), Outcome::SelfTestFailed), (E::SelfTestTimedOut, Outcome::SelfTestTimedOut)] {
            let (s, fx) = run(&[E::Start, E::Saved, E::Built { changed: true }, event, E::Restored]);
            assert_eq!((s.phase, s.outcome, s.restored), (P::Finished, Some(outcome), Some(true)));
            assert!(fx.iter().flatten().all(|x| !matches!(x, X::Launch | X::Watch | X::ExitOld)));
            assert_eq!(fx[3], [X::Restore]);
        }
    }

    #[test]
    fn an_unhealthy_new_instance_is_killed_before_the_restore() {
        let (s, fx) = run(&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Switch, E::Launched, E::Unhealthy(why())]);
        assert_eq!((s.phase, fx.last().unwrap().as_slice()), (P::Restoring, [X::KillNew, X::Restore].as_slice()));
        let (s, _) = step(&s, E::Restored).unwrap();
        assert_eq!((s.outcome, s.restored), (Some(Outcome::Unhealthy), Some(true)));

        let (s, fx) = run(&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Switch, E::LaunchFailed(why())]);
        assert_eq!((s.phase, fx.last().unwrap().as_slice()), (P::Restoring, [X::Restore].as_slice()));
        assert_eq!(step(&s, E::Restored).unwrap().0.outcome, Some(Outcome::LaunchFailed));
    }

    #[test]
    fn cancel_at_each_phase() {
        // Before anything on disk changed: no restore.
        let (s, fx) = run(&[E::Start, E::Cancel]);
        assert_eq!((s.phase, s.outcome, s.restored, fx[1].as_slice()), (P::Finished, Some(Outcome::Cancelled), None, [].as_slice()));
        // From the build on: restore, and kill the new instance when there is one.
        let cases: [(&[Event], &[Effect]); 4] = [
            (&[E::Start, E::Saved, E::Cancel], &[X::Restore]),
            (&[E::Start, E::Saved, E::Built { changed: true }, E::Cancel], &[X::Restore]),
            (&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Cancel], &[X::Restore]),
            (&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Switch, E::Launched, E::Cancel], &[X::KillNew, X::Restore]),
        ];
        for (events, effects) in cases {
            let (s, fx) = run(events);
            assert_eq!((s.phase, fx.last().unwrap().as_slice()), (P::Restoring, effects), "{events:?}");
            let (s, _) = step(&s, E::Restored).unwrap();
            assert_eq!((s.phase, s.outcome, s.restored), (P::Finished, Some(Outcome::Cancelled), Some(true)));
        }
        // Not while idle, launching or restoring.
        assert!(step(&State::default(), E::Cancel).is_err());
        let (s, _) = run(&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Switch]);
        assert!(step(&s, E::Cancel).is_err());
        let (s, _) = run(&[E::Start, E::Saved, E::BuildFailed(why())]);
        assert!(step(&s, E::Cancel).is_err());
    }

    #[test]
    fn an_unchanged_build_stops_without_touching_anything() {
        let (s, fx) = run(&[E::Start, E::Saved, E::Built { changed: false }]);
        assert_eq!((s.phase, s.outcome, s.restored, fx[2].as_slice()), (P::Finished, Some(Outcome::Unchanged), None, [].as_slice()));
    }

    #[test]
    fn a_failed_save_stops_before_the_build() {
        let (s, fx) = run(&[E::Start, E::SaveFailed(why())]);
        assert_eq!((s.phase, s.outcome, s.restored, fx[1].as_slice()), (P::Finished, Some(Outcome::SaveFailed), None, [].as_slice()));
    }

    #[test]
    fn a_failed_restore_is_reported() {
        let (s, _) = run(&[E::Start, E::Saved, E::BuildFailed(why()), E::RestoreFailed("disk full".into())]);
        assert_eq!((s.outcome, s.restored), (Some(Outcome::BuildFailed), Some(false)));
        assert_eq!(s.detail.as_deref(), Some("why; and the saved build could not be put back: disk full"));
        let (s, _) = run(&[E::Start, E::Saved, E::Cancel, E::RestoreFailed("disk full".into())]);
        assert_eq!(s.detail.as_deref(), Some("the saved build could not be put back: disk full"));
    }

    #[test]
    fn only_one_upgrade_at_a_time() {
        let sequences: [&[Event]; 7] = [
            &[E::Start],
            &[E::Start, E::Saved],
            &[E::Start, E::Saved, E::Built { changed: true }],
            &[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed],
            &[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Switch],
            &[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestPassed, E::Switch, E::Launched],
            &[E::Rollback],
        ];
        for events in sequences {
            let (s, _) = run(events);
            assert!(s.busy());
            for again in [E::Start, E::Rollback] {
                let err = step(&s, again).unwrap_err();
                assert!(err.to_string().contains("already in progress"), "{err}");
            }
        }
        // After it ended, a new one may start, with a clean state.
        let (s, _) = run(&[E::Start, E::Saved, E::BuildFailed(why()), E::Restored, E::Start]);
        assert_eq!(s, State { phase: P::Saving, ..State::default() });
    }

    #[test]
    fn switch_needs_a_tested_build() {
        for events in [&[][..], &[E::Start], &[E::Start, E::Saved], &[E::Start, E::Saved, E::Built { changed: true }], &[E::Start, E::Saved, E::Built { changed: false }]] {
            let (s, _) = run(events);
            assert!(step(&s, E::Switch).is_err(), "{events:?}");
        }
        // Events from the wrong phase are refused, not ignored into a wrong state.
        let (s, _) = run(&[E::Start]);
        for e in [E::Built { changed: true }, E::SelfTestPassed, E::Launched, E::Healthy, E::Restored, E::Swapped] {
            assert!(step(&s, e).is_err());
        }
    }

    #[test]
    fn rollback_swaps_launches_and_swaps_back_on_failure() {
        let (s, fx) = run(&[E::Rollback, E::Swapped, E::Launched, E::Healthy]);
        assert_eq!((s.mode, s.outcome), (Mode::Rollback, Some(Outcome::Switched)));
        assert_eq!(fx, [vec![X::Swap], vec![X::Launch], vec![X::Watch], vec![X::ExitOld]]);

        let (s, fx) = run(&[E::Rollback, E::SwapFailed(why())]);
        assert_eq!((s.phase, s.outcome, fx[1].as_slice()), (P::Finished, Some(Outcome::RollbackFailed), [].as_slice()));

        let (s, fx) = run(&[E::Rollback, E::Swapped, E::Launched, E::Unhealthy(why()), E::Restored]);
        assert_eq!(fx[3], [X::KillNew, X::SwapBack]);
        assert_eq!((s.outcome, s.restored, s.mode), (Some(Outcome::Unhealthy), Some(true), Mode::Rollback));

        let (_, fx) = run(&[E::Rollback, E::Swapped, E::LaunchFailed(why())]);
        assert_eq!(fx[2], [X::SwapBack]);
    }

    #[test]
    fn state_serializes_for_the_interface() {
        let (s, _) = run(&[E::Start, E::Saved, E::Built { changed: true }, E::SelfTestTimedOut, E::Restored]);
        assert_eq!(serde_json::to_value(&s).unwrap(), serde_json::json!({"phase":"finished","mode":"upgrade","outcome":"self_test_timed_out","detail":null,"restored":true}));
        assert_eq!(serde_json::to_value(Phase::SelfTest).unwrap(), "self_test");
    }
}
