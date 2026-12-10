//! The proactive engine: observations → suggestions → a delivery decision.
//!
//! Each suggestion is reviewed by the constitution before it is shown (as a
//! `Notify` proposal) and so is each of its actions (refused actions are
//! removed; the others carry their verdict so the UI knows which need a click
//! or a live confirmation). Nothing executes here.
//!
//! Delivery:
//!
//! | urgency  | quiet hours | budget used | user focused | result     |
//! |----------|-------------|-------------|--------------|------------|
//! | Low      | any         | any         | any          | Inbox      |
//! | Normal   | yes         | –           | –            | Digest     |
//! | Normal   | no          | yes         | –            | Digest     |
//! | Normal   | no          | no          | yes          | Inbox      |
//! | Normal   | no          | no          | no           | Interrupt  |
//! | High     | yes         | –           | –            | Digest     |
//! | High     | no          | any         | any          | Interrupt  |
//! | Critical | any         | any         | any          | Interrupt  |
//!
//! Plus: "never for this kind" and snoozes suppress everything below
//! Critical; repeats inside the cooldown are suppressed; a kind dismissed
//! three times (and accepted less than half as often) is demoted one level.

use crate::ambient::{ObsKind, Observation, SourceKind};
use crate::constitution::{self, Context, Origin, Proposal, Safety, Settings, Verdict};
use crate::{Now, Urgency};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Typing within this many seconds counts as focus.
pub const FOCUS_WINDOW_SECS: u64 = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionProposal {
    pub label: String,
    pub proposal: Proposal,
    /// Filled in by the engine (review at suggestion time). Re-review with
    /// [`authorize`] when the user clicks.
    pub verdict: Option<Verdict>,
}

impl ActionProposal {
    pub fn new(label: &str, proposal: Proposal) -> Self {
        Self {
            label: label.into(),
            proposal,
            verdict: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: String,
    /// Feedback is learned per kind (e.g. `build.failed`).
    pub kind: String,
    pub dedupe_key: String,
    pub title: String,
    pub body: String,
    /// Why the assistant is saying this (shown on "why?").
    pub why: String,
    pub urgency: Urgency,
    pub actions: Vec<ActionProposal>,
    /// Actions removed by the constitution, with the principle slug.
    pub refused_actions: Vec<(String, String)>,
    pub created: u64,
    pub expires: u64,
    pub observation_id: Option<u64>,
    /// Ordering score for the inbox (higher first).
    pub score: f32,
    /// The line to say aloud, in the persona's voice (`persona::status_line`),
    /// when it differs from the title. Filled in by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoken: Option<String>,
}

/// What a rule produces; the engine fills in ids, timing and verdicts.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub kind: String,
    pub dedupe_key: String,
    pub title: String,
    pub body: String,
    pub why: String,
    pub urgency: Urgency,
    pub actions: Vec<ActionProposal>,
    pub ttl_secs: u64,
}

/// A rule turns an observation into a suggestion draft. The lead can add
/// its own; [`BuiltinRules`] covers the standard sources.
pub trait Rule {
    fn draft(&self, obs: &Observation, now: Now) -> Option<Draft>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "delivery", rename_all = "snake_case")]
pub enum Delivery {
    /// Toast / spoken alert now.
    Interrupt,
    /// Silent: appears in the assistant panel.
    Inbox,
    /// Saved for the next briefing (quiet hours / budget).
    Digest,
    /// Not shown.
    Suppressed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub suggestion: Suggestion,
    pub delivery: Delivery,
    pub notify_verdict: Verdict,
}

/// The "activity" signal from the UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// The focused column is a text/code editor.
    pub editor_focused: bool,
    /// Last keystroke in that editor.
    pub last_typing_unix: u64,
    /// The user switched on Focus mode / Do-not-disturb.
    pub focus_mode: bool,
}

impl Activity {
    pub fn is_focused(&self, now: Now) -> bool {
        self.focus_mode
            || (self.editor_focused
                && now.unix.saturating_sub(self.last_typing_unix) <= FOCUS_WINDOW_SECS)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "feedback", rename_all = "snake_case")]
pub enum Feedback {
    Accepted,
    Dismissed,
    Snooze {
        secs: u64,
    },
    /// "Never suggest this kind again" (Critical safety alerts still show).
    Never,
    /// Undo learning for the kind.
    Reset,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindStats {
    pub accepted: u32,
    pub dismissed: u32,
    pub snoozed_until: u64,
    pub never: bool,
}

impl KindStats {
    fn demoted(&self) -> bool {
        self.dismissed >= 3 && self.dismissed > self.accepted * 2
    }
}

/// What the gate needs about the moment.
pub struct GateInput<'a> {
    pub settings: &'a Settings,
    pub now: Now,
    pub activity: Activity,
    pub enabled_sources: &'a [SourceKind],
    pub assistant_tools: &'a [String],
}

/// Engine state. Serializable so the lead can persist learning across runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Engine {
    stats: BTreeMap<String, KindStats>,
    last_delivered: BTreeMap<String, u64>,
    interrupts: Vec<u64>,
    seq: u64,
}

pub fn cooldown_secs(u: Urgency) -> u64 {
    match u {
        Urgency::Low => 3600,
        Urgency::Normal => 900,
        Urgency::High => 300,
        Urgency::Critical => 60,
    }
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self, kind: &str) -> KindStats {
        self.stats.get(kind).copied().unwrap_or_default()
    }

    pub fn all_stats(&self) -> &BTreeMap<String, KindStats> {
        &self.stats
    }

    pub fn interruptions_last_hour(&self, now: Now) -> u32 {
        self.interrupts
            .iter()
            .filter(|t| now.unix.saturating_sub(**t) < 3600)
            .count() as u32
    }

    pub fn feedback(&mut self, kind: &str, f: Feedback, now: Now) {
        let s = self.stats.entry(kind.to_string()).or_default();
        match f {
            Feedback::Accepted => s.accepted += 1,
            Feedback::Dismissed => s.dismissed += 1,
            Feedback::Snooze { secs } => s.snoozed_until = now.unix + secs.min(30 * 86_400),
            Feedback::Never => s.never = true,
            Feedback::Reset => *s = KindStats::default(),
        }
    }

    /// Run the built-in rules on an observation.
    pub fn ingest(&mut self, obs: &Observation, gate: &GateInput) -> Option<Decision> {
        self.ingest_with(obs, &BuiltinRules, gate)
    }

    pub fn ingest_with(
        &mut self,
        obs: &Observation,
        rule: &dyn Rule,
        gate: &GateInput,
    ) -> Option<Decision> {
        let draft = rule.draft(obs, gate.now)?;
        Some(self.decide(draft, Some(obs.id), gate))
    }

    /// Gate a draft (from a rule, or from the lead directly).
    pub fn decide(
        &mut self,
        draft: Draft,
        observation_id: Option<u64>,
        gate: &GateInput,
    ) -> Decision {
        let now = gate.now;
        let stats = self.stats(&draft.kind);
        let mut urgency = draft.urgency;
        if stats.demoted() {
            urgency = urgency.demote();
        }
        self.seq += 1;

        // Review each action as a proactive proposal.
        let mut cx = Context::new(gate.settings, now, Origin::Proactive);
        cx.enabled_sources = gate.enabled_sources;
        cx.assistant_tools = gate.assistant_tools;
        let mut actions = Vec::new();
        let mut refused_actions = Vec::new();
        for mut a in draft.actions {
            let v = constitution::review(&a.proposal, &cx);
            match &v {
                Verdict::Refuse { principle, .. } => {
                    refused_actions.push((a.label.clone(), principle.slug().to_string()))
                }
                _ => {
                    a.verdict = Some(v);
                    actions.push(a);
                }
            }
        }

        let base = match urgency {
            Urgency::Low => 1.0,
            Urgency::Normal => 2.0,
            Urgency::High => 3.0,
            Urgency::Critical => 4.0,
        };
        let learned = (stats.accepted as f32 - stats.dismissed as f32).clamp(-5.0, 5.0) * 0.1;
        let suggestion = Suggestion {
            id: format!("{}#{}", draft.dedupe_key, self.seq),
            kind: draft.kind.clone(),
            dedupe_key: draft.dedupe_key.clone(),
            title: draft.title,
            body: draft.body,
            why: draft.why,
            urgency,
            actions,
            refused_actions,
            created: now.unix,
            expires: now.unix + draft.ttl_secs,
            observation_id,
            score: base + learned,
            spoken: None,
        };

        let suppress = |reason: &str, v: Verdict| Decision {
            suggestion: suggestion.clone(),
            delivery: Delivery::Suppressed {
                reason: reason.into(),
            },
            notify_verdict: v,
        };

        if urgency < Urgency::Critical {
            if stats.never {
                return suppress(
                    "you asked me not to suggest this kind of thing",
                    Verdict::Allow,
                );
            }
            if stats.snoozed_until > now.unix {
                return suppress("snoozed", Verdict::Allow);
            }
        }
        if let Some(last) = self.last_delivered.get(&draft.dedupe_key) {
            if now.unix.saturating_sub(*last) < cooldown_secs(urgency) {
                return suppress("already told you recently", Verdict::Allow);
            }
        }

        let notify = Proposal::Notify {
            kind: draft.kind.clone(),
            urgency,
        };
        cx.interruptions_last_hour = self.interruptions_last_hour(now);
        let verdict = constitution::review(&notify, &cx);
        let delivery = if urgency == Urgency::Low {
            Delivery::Inbox
        } else if !verdict.is_allow() {
            Delivery::Digest
        } else if urgency < Urgency::High && gate.activity.is_focused(now) {
            Delivery::Inbox
        } else {
            Delivery::Interrupt
        };
        if delivery == Delivery::Interrupt {
            self.interrupts.push(now.unix);
            self.interrupts
                .retain(|t| now.unix.saturating_sub(*t) < 3600);
        }
        self.last_delivered.insert(draft.dedupe_key, now.unix);
        Decision {
            suggestion,
            delivery,
            notify_verdict: verdict,
        }
    }
}

/// Re-review an action when the user clicks it. A click is a direct user
/// command; actions that need a live confirmation (actuation, money,
/// messages) still return `AskUser` until the UI shows
/// `proposal.describe()` in a confirm dialog and passes the resulting
/// [`constitution::Confirmation`] in `cx`.
pub fn authorize(action: &ActionProposal, cx: &Context) -> Verdict {
    let mut cx = cx.clone();
    cx.origin = Origin::UserCommand;
    constitution::review(&action.proposal, &cx)
}

fn read_tool(name: &str, args: &str, target: &str) -> Proposal {
    Proposal::ToolCall {
        name: name.into(),
        safety: Safety::ReadOnly,
        args_summary: args.into(),
        targets: vec![target.into()],
        scope: None,
    }
}

/// The standard rules for every [`ObsKind`].
pub struct BuiltinRules;

impl Rule for BuiltinRules {
    fn draft(&self, obs: &Observation, now: Now) -> Option<Draft> {
        use ObsKind::*;
        let subj = obs.subject.as_str();
        let src = obs.source.label();
        let why = |what: &str| format!("You enabled {src}; {what}.");
        let d =
            |title: String, body: String, why: String, actions: Vec<ActionProposal>, ttl: u64| {
                Draft {
                    kind: obs.key().to_string(),
                    dedupe_key: format!("{}:{}", obs.key(), subj),
                    title,
                    body,
                    why,
                    urgency: obs.urgency,
                    actions,
                    ttl_secs: ttl,
                }
            };
        let draft = match &obs.kind {
            BuildFailed { errors, .. } => d(
                format!("Build failed ({errors} error{})", if *errors == 1 { "" } else { "s" }),
                obs.summary.clone(),
                why("the last build of this project failed"),
                vec![
                    ActionProposal::new("Open diagnostics", read_tool("diagnostics.open", "", subj)),
                    ActionProposal::new("Explain the first error", read_tool("assistant.explain_build", "first error", subj)),
                ],
                3600,
            ),
            BuildPassed { secs, warnings } if *warnings > 0 || *secs >= 60 => d(
                "Build passed".into(),
                obs.summary.clone(),
                why("a build finished"),
                if *warnings > 0 {
                    vec![ActionProposal::new("Open warnings", read_tool("diagnostics.open", "warnings", subj))]
                } else {
                    vec![]
                },
                1800,
            ),
            FlashFailed { .. } => d(
                "Flash failed".into(),
                obs.summary.clone(),
                why("flashing the board failed"),
                vec![ActionProposal::new("Show flash log", read_tool("build.log", "flash", subj))],
                1800,
            ),
            SerialErrorPattern { port, pattern } => d(
                format!("{pattern} on {port}"),
                if pattern == "brownout" {
                    format!("{}. Check the supply and the USB cable.", obs.summary)
                } else {
                    obs.summary.clone()
                },
                why("a known crash pattern appeared in serial output (the line itself was not kept)"),
                vec![ActionProposal::new("Open serial monitor", read_tool("serial.monitor", "", port))],
                1800,
            ),
            DeviceConnected { port } => d(
                format!("Device on {port}"),
                format!("Something connected on {port}. Open a serial monitor?"),
                why("a serial device appeared"),
                vec![ActionProposal::new("Open serial monitor", read_tool("serial.monitor", "", port))],
                600,
            ),
            PrintFailed { job, .. } => d(
                format!("Print failed: {job}"),
                obs.summary.clone(),
                why("the printer reported a failure"),
                vec![
                    ActionProposal::new("Show camera snapshot", read_tool("printer.snapshot", "", subj)),
                    ActionProposal::new(
                        "Pause the printer",
                        Proposal::Actuate {
                            device: subj.into(),
                            action: "pause print".into(),
                        },
                    ),
                ],
                3600,
            ),
            PrintFinished { job, .. } => d(
                format!("Print done: {job}"),
                obs.summary.clone(),
                why("a print you started finished"),
                vec![ActionProposal::new("Show camera snapshot", read_tool("printer.snapshot", "", subj))],
                6 * 3600,
            ),
            ThermalAlarm { sensor, .. } => d(
                format!("Thermal alarm: {sensor}"),
                format!("{}. Check the bench now.", obs.summary),
                why("a thermal alarm fired"),
                vec![ActionProposal::new(
                    "Cut heater power",
                    Proposal::Actuate {
                        device: sensor.clone(),
                        action: "heater power off".into(),
                    },
                )],
                1800,
            ),
            InstrumentOutOfRange { instrument, .. } => d(
                format!("{instrument} out of range"),
                obs.summary.clone(),
                why("a reading left the range you set"),
                vec![
                    ActionProposal::new("Open instrument panel", read_tool("instrument.open", "", instrument)),
                    ActionProposal::new(
                        "Turn the output off",
                        Proposal::Actuate {
                            device: instrument.clone(),
                            action: "output off".into(),
                        },
                    ),
                ],
                1800,
            ),
            CheckResult { failed, suite, .. } if *failed > 0 => d(
                format!("{failed} check{} failing", if *failed == 1 { "" } else { "s" }),
                obs.summary.clone(),
                why("checks ran with failures"),
                vec![ActionProposal::new("Open failing checks", read_tool("checks.open", "failed", suite))],
                3600,
            ),
            PlanStepWaiting { plan, step } => d(
                "A plan is waiting on you".into(),
                obs.summary.clone(),
                why(&format!("the step \"{step}\" needs your decision")),
                vec![ActionProposal::new("Open plan", read_tool("plan.open", "", plan))],
                12 * 3600,
            ),
            CalendarDue { title, due_unix } => d(
                format!("Coming up: {title}"),
                format!("{title} at {}", crate::fmt_hhmm(*due_unix, now.utc_offset_secs)),
                why("a calendar item is due"),
                vec![ActionProposal::new("Open planner", read_tool("planner.open", "", title))],
                due_unix.saturating_sub(now.unix) + 1800,
            ),
            TaskDone { task, .. } => d(
                obs.summary.clone(),
                obs.summary.clone(),
                why(&format!("{task} was running")),
                vec![],
                3600,
            ),
            FileChangedExternally { path, .. } => d(
                "File changed outside the app".into(),
                obs.summary.clone(),
                why("an open file was changed by another tool"),
                vec![ActionProposal::new("Show diff", read_tool("vcs.diff", "", path))],
                1800,
            ),
            HostHealth { ok: false, host, .. } => d(
                format!("{host} unhealthy"),
                obs.summary.clone(),
                why("a model or fleet host failed its health check"),
                vec![ActionProposal::new("Open fleet panel", read_tool("fleet.open", "", host))],
                1800,
            ),
            _ => return None,
        };
        Some(draft)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ambient::SourceRegistry;
    use crate::constitution::{Autonomy, QuietHours};

    fn noon() -> Now {
        Now::new(1_795_046_400 + 12 * 3600, 0)
    }

    fn setup() -> (SourceRegistry, Settings) {
        let mut r = SourceRegistry::new();
        for s in SourceKind::ALL {
            r.set_enabled(s, true);
        }
        let s = Settings {
            quiet_hours: Some(QuietHours {
                start_minute: 22 * 60,
                end_minute: 7 * 60,
            }),
            interruptions_per_hour: 2,
            ..Settings::default()
        };
        (r, s)
    }

    fn gate<'a>(
        s: &'a Settings,
        now: Now,
        activity: Activity,
        enabled: &'a [SourceKind],
    ) -> GateInput<'a> {
        GateInput {
            settings: s,
            now,
            activity,
            enabled_sources: enabled,
            assistant_tools: &[],
        }
    }

    fn fail(_subject: &str) -> ObsKind {
        ObsKind::BuildFailed {
            errors: 2,
            first_error: None,
        }
    }

    #[test]
    fn budget_quiet_hours_focus() {
        let (mut r, s) = setup();
        let en = r.enabled();
        let mut e = Engine::new();
        let now = noon();
        // Normal, not focused → interrupt, until the budget (2/h) is used.
        let mut deliveries = vec![];
        for subj in ["a", "b", "c"] {
            let o = r.observe(fail(subj), subj, now).unwrap();
            deliveries.push(
                e.ingest(&o, &gate(&s, now, Activity::default(), &en))
                    .unwrap()
                    .delivery,
            );
        }
        assert_eq!(
            deliveries,
            vec![Delivery::Interrupt, Delivery::Interrupt, Delivery::Digest]
        );
        // High still interrupts over budget.
        let o = r
            .observe(
                ObsKind::PrintFailed {
                    job: "lid".into(),
                    reason: "spaghetti".into(),
                },
                "mk4",
                now,
            )
            .unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, now, Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Interrupt
        );

        // Focus: Normal goes to Inbox, High interrupts.
        let mut e = Engine::new();
        let typing = Activity {
            editor_focused: true,
            last_typing_unix: now.unix - 5,
            focus_mode: false,
        };
        let o = r.observe(fail("d"), "d", now).unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, now, typing, &en)).unwrap().delivery,
            Delivery::Inbox
        );
        let o = r
            .observe(
                ObsKind::InstrumentOutOfRange {
                    instrument: "DMM".into(),
                    quantity: "V".into(),
                    value: 5.2,
                    low: 3.0,
                    high: 3.6,
                },
                "DMM",
                now,
            )
            .unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, now, typing, &en)).unwrap().delivery,
            Delivery::Interrupt
        );
        // Typing long ago is not focus.
        let idle = Activity {
            last_typing_unix: now.unix - 600,
            ..typing
        };
        assert!(!idle.is_focused(now));

        // Quiet hours: High → Digest, Critical → Interrupt.
        let night = Now::new(1_795_046_400 + 23 * 3600, 0);
        let mut e = Engine::new();
        let o = r
            .observe(
                ObsKind::PrintFailed {
                    job: "x".into(),
                    reason: "r".into(),
                },
                "mk4",
                night,
            )
            .unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, night, Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Digest
        );
        let o = r
            .observe(
                ObsKind::ThermalAlarm {
                    sensor: "bed".into(),
                    celsius: 140.0,
                },
                "bed",
                night,
            )
            .unwrap();
        let d = e.ingest(&o, &gate(&s, night, typing, &en)).unwrap();
        assert_eq!(d.delivery, Delivery::Interrupt);
        // The actuation action survives but needs confirmation.
        assert_eq!(
            d.suggestion.actions[0].verdict.as_ref().unwrap().label(),
            "ask_user"
        );

        // Low never interrupts.
        let o = r
            .observe(
                ObsKind::DeviceConnected {
                    port: "/dev/ttyACM0".into(),
                },
                "/dev/ttyACM0",
                now,
            )
            .unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, now, Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Inbox
        );
    }

    #[test]
    fn dedupe_cooldown_and_learning() {
        let (mut r, s) = setup();
        let en = r.enabled();
        let mut e = Engine::new();
        let now = noon();
        let o = r.observe(fail("p"), "p", now).unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, now, Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Interrupt
        );
        let o = r.observe(fail("p"), "p", now.plus(60)).unwrap();
        assert!(matches!(
            e.ingest(&o, &gate(&s, now.plus(60), Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Suppressed { .. }
        ));
        let later = now.plus(cooldown_secs(Urgency::Normal) + 1);
        let o = r.observe(fail("p"), "p", later).unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, later, Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Interrupt
        );

        // Learning: three dismissals demote Normal → Low (Inbox).
        for _ in 0..3 {
            e.feedback("build.failed", Feedback::Dismissed, now);
        }
        let t = later.plus(10_000);
        let o = r.observe(fail("q"), "q", t).unwrap();
        let d = e
            .ingest(&o, &gate(&s, t, Activity::default(), &en))
            .unwrap();
        assert_eq!(d.suggestion.urgency, Urgency::Low);
        assert_eq!(d.delivery, Delivery::Inbox);
        // Accepting enough restores it.
        e.feedback("build.failed", Feedback::Accepted, t);
        e.feedback("build.failed", Feedback::Accepted, t);
        let o = r.observe(fail("r"), "r", t).unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, t, Activity::default(), &en))
                .unwrap()
                .suggestion
                .urgency,
            Urgency::Normal
        );

        // Snooze and never.
        e.feedback("build.failed", Feedback::Snooze { secs: 3600 }, t);
        let o = r.observe(fail("s"), "s", t.plus(5)).unwrap();
        assert!(matches!(
            e.ingest(&o, &gate(&s, t.plus(5), Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Suppressed { .. }
        ));
        e.feedback("thermal.alarm", Feedback::Never, t);
        let o = r
            .observe(
                ObsKind::ThermalAlarm {
                    sensor: "bed".into(),
                    celsius: 99.0,
                },
                "bed",
                t,
            )
            .unwrap();
        assert_eq!(
            e.ingest(&o, &gate(&s, t, Activity::default(), &en))
                .unwrap()
                .delivery,
            Delivery::Interrupt,
            "critical ignores never"
        );
        e.feedback("build.failed", Feedback::Reset, t);
        assert_eq!(e.stats("build.failed"), KindStats::default());
        // state round-trips
        let json = serde_json::to_string(&e).unwrap();
        let e2: Engine = serde_json::from_str(&json).unwrap();
        assert!(e2.stats("thermal.alarm").never);
    }

    #[test]
    fn actions_reviewed_and_authorized() {
        let (mut r, mut s) = setup();
        s.autonomy = Autonomy::Advise;
        let en = r.enabled();
        let mut e = Engine::new();
        let now = noon();
        let o = r.observe(fail("p"), "p", now).unwrap();
        let d = e
            .ingest(&o, &gate(&s, now, Activity::default(), &en))
            .unwrap();
        // Advise + proactive read-only → ask
        assert!(d
            .suggestion
            .actions
            .iter()
            .all(|a| a.verdict.as_ref().unwrap().label() == "ask_user"));
        // user click → allowed
        let cx = Context::new(&s, now, Origin::Proactive);
        assert!(authorize(&d.suggestion.actions[0], &cx).is_allow());
        // A refused action is removed.
        let draft = Draft {
            kind: "x".into(),
            dedupe_key: "x".into(),
            title: "t".into(),
            body: "b".into(),
            why: "w".into(),
            urgency: Urgency::Normal,
            actions: vec![ActionProposal::new(
                "Raise my permissions",
                Proposal::PermissionChange {
                    target: "flash".into(),
                    raises: true,
                    actor: crate::constitution::Actor::Assistant,
                },
            )],
            ttl_secs: 60,
        };
        let d = e.decide(draft, None, &gate(&s, now, Activity::default(), &en));
        assert!(d.suggestion.actions.is_empty());
        assert_eq!(d.suggestion.refused_actions[0].1, "no-self-escalation");
    }
}
