//! Ambient awareness: a short-lived, summarised record of what is happening
//! in the workshop, from the sources the user enabled — and nothing else.
//!
//! * Every source starts **disabled**. The user enables each one.
//! * A signal from a disabled source is dropped before anything is kept.
//! * Disabling a source purges what was kept from it.
//! * Observations are template summaries (no raw serial lines, no file
//!   contents) and expire after the source's retention.

use crate::{clip, Now, Urgency};
use mn_events::{Event, Topic};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Cap on kept observations; the oldest go first.
pub const MAX_OBSERVATIONS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Compile / flash results.
    Build,
    /// Serial devices: connect/disconnect, crash and error patterns.
    Serial,
    /// 3D printers / CNC: state, progress, failures.
    Printer,
    /// Bench instruments (SCPI etc.): readings outside a set range.
    Instrument,
    /// Test and check results.
    Checks,
    /// Plan steps waiting on the user.
    Plans,
    /// Calendar / planner items due.
    Calendar,
    /// Long-running tasks finishing.
    Tasks,
    /// Files changed by an outside tool.
    Files,
    /// Model and fleet host health.
    Fleet,
    /// Thermal alarms (thermal camera / sensors).
    Thermal,
}

impl SourceKind {
    pub const ALL: [SourceKind; 11] = [
        SourceKind::Build,
        SourceKind::Serial,
        SourceKind::Printer,
        SourceKind::Instrument,
        SourceKind::Checks,
        SourceKind::Plans,
        SourceKind::Calendar,
        SourceKind::Tasks,
        SourceKind::Files,
        SourceKind::Fleet,
        SourceKind::Thermal,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SourceKind::Build => "build",
            SourceKind::Serial => "serial",
            SourceKind::Printer => "printer",
            SourceKind::Instrument => "instrument",
            SourceKind::Checks => "checks",
            SourceKind::Plans => "plans",
            SourceKind::Calendar => "calendar",
            SourceKind::Tasks => "tasks",
            SourceKind::Files => "files",
            SourceKind::Fleet => "fleet",
            SourceKind::Thermal => "thermal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Build => "builds",
            SourceKind::Serial => "serial devices",
            SourceKind::Printer => "printers",
            SourceKind::Instrument => "instruments",
            SourceKind::Checks => "tests and checks",
            SourceKind::Plans => "plans",
            SourceKind::Calendar => "calendar",
            SourceKind::Tasks => "long-running tasks",
            SourceKind::Files => "outside file changes",
            SourceKind::Fleet => "model and fleet hosts",
            SourceKind::Thermal => "thermal alarms",
        }
    }

    /// Default retention for kept observations.
    pub fn default_retention_secs(self) -> u64 {
        match self {
            SourceKind::Fleet | SourceKind::Files => 3600,
            SourceKind::Printer | SourceKind::Instrument | SourceKind::Thermal => 6 * 3600,
            _ => 24 * 3600,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    pub enabled: bool,
    pub retention_secs: u64,
}

/// What happened, already summarised.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ObsKind {
    BuildPassed {
        secs: u64,
        warnings: u32,
    },
    BuildFailed {
        errors: u32,
        first_error: Option<String>,
    },
    FlashOk,
    FlashFailed {
        reason: Option<String>,
    },
    DeviceConnected {
        port: String,
    },
    DeviceDisconnected {
        port: String,
    },
    SerialErrorPattern {
        port: String,
        pattern: String,
    },
    PrintStarted {
        job: String,
    },
    PrintProgress {
        job: String,
        percent: u8,
    },
    PrintFinished {
        job: String,
        secs: u64,
    },
    PrintFailed {
        job: String,
        reason: String,
    },
    InstrumentOutOfRange {
        instrument: String,
        quantity: String,
        value: f64,
        low: f64,
        high: f64,
    },
    CheckResult {
        suite: String,
        passed: u32,
        failed: u32,
    },
    PlanStepWaiting {
        plan: String,
        step: String,
    },
    CalendarDue {
        title: String,
        due_unix: u64,
    },
    TaskDone {
        task: String,
        secs: u64,
        ok: bool,
    },
    FileChangedExternally {
        path: String,
        tool: Option<String>,
    },
    HostHealth {
        host: String,
        ok: bool,
        detail: String,
    },
    ThermalAlarm {
        sensor: String,
        celsius: f64,
    },
}

impl ObsKind {
    pub fn source(&self) -> SourceKind {
        use ObsKind::*;
        match self {
            BuildPassed { .. } | BuildFailed { .. } | FlashOk | FlashFailed { .. } => {
                SourceKind::Build
            }
            DeviceConnected { .. } | DeviceDisconnected { .. } | SerialErrorPattern { .. } => {
                SourceKind::Serial
            }
            PrintStarted { .. }
            | PrintProgress { .. }
            | PrintFinished { .. }
            | PrintFailed { .. } => SourceKind::Printer,
            InstrumentOutOfRange { .. } => SourceKind::Instrument,
            CheckResult { .. } => SourceKind::Checks,
            PlanStepWaiting { .. } => SourceKind::Plans,
            CalendarDue { .. } => SourceKind::Calendar,
            TaskDone { .. } => SourceKind::Tasks,
            FileChangedExternally { .. } => SourceKind::Files,
            HostHealth { .. } => SourceKind::Fleet,
            ThermalAlarm { .. } => SourceKind::Thermal,
        }
    }

    /// Stable kind key, e.g. `build.failed`. Feedback is learned per key.
    pub fn key(&self) -> &'static str {
        use ObsKind::*;
        match self {
            BuildPassed { .. } => "build.passed",
            BuildFailed { .. } => "build.failed",
            FlashOk => "flash.ok",
            FlashFailed { .. } => "flash.failed",
            DeviceConnected { .. } => "serial.connected",
            DeviceDisconnected { .. } => "serial.disconnected",
            SerialErrorPattern { .. } => "serial.error_pattern",
            PrintStarted { .. } => "print.started",
            PrintProgress { .. } => "print.progress",
            PrintFinished { .. } => "print.finished",
            PrintFailed { .. } => "print.failed",
            InstrumentOutOfRange { .. } => "instrument.out_of_range",
            CheckResult { .. } => "checks.result",
            PlanStepWaiting { .. } => "plan.waiting",
            CalendarDue { .. } => "calendar.due",
            TaskDone { .. } => "task.done",
            FileChangedExternally { .. } => "files.external_change",
            HostHealth { .. } => "fleet.health",
            ThermalAlarm { .. } => "thermal.alarm",
        }
    }

    pub fn urgency(&self) -> Urgency {
        use ObsKind::*;
        match self {
            ThermalAlarm { .. } => Urgency::Critical,
            PrintFailed { .. } | InstrumentOutOfRange { .. } => Urgency::High,
            SerialErrorPattern { pattern, .. } if pattern == "brownout" => Urgency::High,
            BuildFailed { .. }
            | FlashFailed { .. }
            | SerialErrorPattern { .. }
            | PrintFinished { .. }
            | PlanStepWaiting { .. }
            | CalendarDue { .. } => Urgency::Normal,
            CheckResult { failed, .. } if *failed > 0 => Urgency::Normal,
            HostHealth { ok: false, .. } => Urgency::Normal,
            TaskDone { ok: false, .. } => Urgency::Normal,
            _ => Urgency::Low,
        }
    }

    /// One-line summary (≤ 160 chars).
    pub fn summary(&self) -> String {
        use ObsKind::*;
        let s = match self {
            BuildPassed { secs, warnings } => format!(
                "Build passed in {secs} s; {warnings} warning{}",
                if *warnings == 1 { "" } else { "s" }
            ),
            BuildFailed {
                errors,
                first_error,
            } => match first_error {
                Some(e) => format!("Build failed with {errors} error(s): {e}"),
                None => format!("Build failed with {errors} error(s)"),
            },
            FlashOk => "Flash succeeded".into(),
            FlashFailed { reason } => match reason {
                Some(r) => format!("Flash failed: {r}"),
                None => "Flash failed".into(),
            },
            DeviceConnected { port } => format!("Device connected on {port}"),
            DeviceDisconnected { port } => format!("Device disconnected from {port}"),
            SerialErrorPattern { port, pattern } => {
                format!("{port}: {pattern} seen in serial output")
            }
            PrintStarted { job } => format!("Print started: {job}"),
            PrintProgress { job, percent } => format!("Print {job} at {percent}%"),
            PrintFinished { job, secs } => format!("Print finished: {job} ({} min)", secs / 60),
            PrintFailed { job, reason } => format!("Print failed: {job} ({reason})"),
            InstrumentOutOfRange {
                instrument,
                quantity,
                value,
                low,
                high,
            } => format!("{instrument}: {quantity} {value} outside {low}..{high}"),
            CheckResult {
                suite,
                passed,
                failed,
            } => {
                format!("{suite}: {passed} passed, {failed} failed")
            }
            PlanStepWaiting { plan, step } => format!("{plan}: \"{step}\" is waiting on you"),
            CalendarDue { title, .. } => format!("Due: {title}"),
            TaskDone { task, secs, ok } => format!(
                "{task} {} after {secs} s",
                if *ok { "finished" } else { "failed" }
            ),
            FileChangedExternally { path, tool } => match tool {
                Some(t) => format!("{path} changed by {t}"),
                None => format!("{path} changed outside the app"),
            },
            HostHealth { host, ok, detail } => {
                format!(
                    "{host} is {}: {detail}",
                    if *ok { "healthy" } else { "unhealthy" }
                )
            }
            ThermalAlarm { sensor, celsius } => {
                format!("Thermal alarm on {sensor}: {celsius:.0} °C")
            }
        };
        clip(&s, 160)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub id: u64,
    pub source: SourceKind,
    pub kind: ObsKind,
    /// Device, project or job this is about.
    pub subject: String,
    pub summary: String,
    pub urgency: Urgency,
    pub at: u64,
    pub expires: u64,
}

impl Observation {
    pub fn key(&self) -> &'static str {
        self.kind.key()
    }
}

/// Per-source switches and the short-lived observation store.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SourceRegistry {
    configs: BTreeMap<SourceKind, SourceConfig>,
    observations: Vec<Observation>,
    next_id: u64,
}

impl SourceRegistry {
    /// All sources disabled.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn config(&self, s: SourceKind) -> SourceConfig {
        self.configs.get(&s).copied().unwrap_or(SourceConfig {
            enabled: false,
            retention_secs: s.default_retention_secs(),
        })
    }

    pub fn configs(&self) -> Vec<(SourceKind, SourceConfig)> {
        SourceKind::ALL
            .iter()
            .map(|s| (*s, self.config(*s)))
            .collect()
    }

    /// Only call from the user's settings UI. Disabling purges kept observations.
    pub fn set_enabled(&mut self, s: SourceKind, enabled: bool) {
        let mut c = self.config(s);
        c.enabled = enabled;
        self.configs.insert(s, c);
        if !enabled {
            self.observations.retain(|o| o.source != s);
        }
    }

    pub fn set_retention(&mut self, s: SourceKind, secs: u64) {
        let mut c = self.config(s);
        c.retention_secs = secs.clamp(60, 7 * 24 * 3600);
        self.configs.insert(s, c);
    }

    pub fn is_enabled(&self, s: SourceKind) -> bool {
        self.config(s).enabled
    }

    pub fn enabled(&self) -> Vec<SourceKind> {
        SourceKind::ALL
            .iter()
            .copied()
            .filter(|s| self.is_enabled(*s))
            .collect()
    }

    /// Record an observation. Returns `None` (and keeps nothing) when the
    /// source is disabled.
    pub fn observe(&mut self, kind: ObsKind, subject: &str, now: Now) -> Option<Observation> {
        let source = kind.source();
        let cfg = self.config(source);
        if !cfg.enabled {
            return None;
        }
        self.prune(now);
        // Progress updates replace the previous one for the same job.
        if let ObsKind::PrintProgress { job, .. } = &kind {
            self.observations
                .retain(|o| !matches!(&o.kind, ObsKind::PrintProgress { job: j, .. } if j == job));
        }
        self.next_id += 1;
        let obs = Observation {
            id: self.next_id,
            source,
            summary: kind.summary(),
            urgency: kind.urgency(),
            subject: clip(subject, 120),
            kind,
            at: now.unix,
            expires: now.unix + cfg.retention_secs,
        };
        self.observations.push(obs.clone());
        if self.observations.len() > MAX_OBSERVATIONS {
            let extra = self.observations.len() - MAX_OBSERVATIONS;
            self.observations.drain(..extra);
        }
        Some(obs)
    }

    /// Map an app event and record it (if its source is enabled).
    pub fn ingest_event(&mut self, event: &Event, now: Now) -> Option<Observation> {
        let (kind, subject) = from_event(event)?;
        self.observe(kind, &subject, now)
    }

    /// Drop expired observations.
    pub fn prune(&mut self, now: Now) {
        self.observations.retain(|o| o.expires > now.unix);
    }

    /// Unexpired observations, oldest first, optionally since a time.
    pub fn recent(&self, now: Now, since: u64) -> Vec<&Observation> {
        self.observations
            .iter()
            .filter(|o| o.expires > now.unix && o.at >= since)
            .collect()
    }

    pub fn forget_all(&mut self) {
        self.observations.clear();
    }
}

/// Recognised crash / error patterns in serial output. Only the pattern name
/// is kept, never the line.
const SERIAL_PATTERNS: &[(&str, &str)] = &[
    ("guru meditation", "crash (Guru Meditation)"),
    ("brownout", "brownout"),
    ("stack overflow", "stack overflow"),
    ("stack smashing", "stack overflow"),
    ("task watchdog", "watchdog reset"),
    ("wdt reset", "watchdog reset"),
    ("rst:0x", "reset"),
    ("assert failed", "assertion failed"),
    ("assertion", "assertion failed"),
    ("hardfault", "hard fault"),
    ("hard fault", "hard fault"),
    ("panic", "panic"),
    ("abort()", "abort"),
    ("out of memory", "out of memory"),
];

pub fn serial_error_pattern(line: &str) -> Option<&'static str> {
    let l = line.to_lowercase();
    SERIAL_PATTERNS
        .iter()
        .find(|(needle, _)| l.contains(needle))
        .map(|(_, name)| *name)
}

/// Map an `mn-events` event to an observation kind + subject. Pure.
pub fn from_event(ev: &Event) -> Option<(ObsKind, String)> {
    let p = &ev.payload;
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let n = |k: &str| p.get(k).and_then(Value::as_u64);
    let f = |k: &str| p.get(k).and_then(Value::as_f64);
    let subject = s("project")
        .or_else(|| s("port"))
        .or_else(|| s("printer"))
        .or_else(|| s("device"))
        .unwrap_or_else(|| ev.source.clone());
    let port = s("port").unwrap_or_else(|| ev.source.clone());
    let job = s("job")
        .or_else(|| s("file"))
        .unwrap_or_else(|| "job".into());
    let kind = match ev.topic {
        Topic::CompileSuccess => ObsKind::BuildPassed {
            secs: n("duration_ms")
                .map(|ms| ms / 1000)
                .or_else(|| n("secs"))
                .unwrap_or(0),
            warnings: n("warnings").unwrap_or(0) as u32,
        },
        Topic::CompileError => ObsKind::BuildFailed {
            errors: n("errors").unwrap_or(1) as u32,
            first_error: s("first_error").map(|e| clip(&e, 100)),
        },
        Topic::FlashSuccess => ObsKind::FlashOk,
        Topic::FlashFail => ObsKind::FlashFailed {
            reason: s("reason").map(|e| clip(&e, 100)),
        },
        Topic::SerialConnect => ObsKind::DeviceConnected { port },
        Topic::SerialDisconnect => ObsKind::DeviceDisconnected { port },
        Topic::SerialData | Topic::SerialRegex => {
            let line = s("line").or_else(|| s("data")).unwrap_or_default();
            let pattern = serial_error_pattern(&line)?;
            ObsKind::SerialErrorPattern {
                port,
                pattern: pattern.into(),
            }
        }
        Topic::PrintStart => ObsKind::PrintStarted { job },
        Topic::PrintLayer => {
            let percent = n("percent").or_else(|| n("progress"))?.min(100) as u8;
            ObsKind::PrintProgress { job, percent }
        }
        Topic::PrintFinish => ObsKind::PrintFinished {
            job,
            secs: n("secs").unwrap_or(0),
        },
        Topic::PrintError => ObsKind::PrintFailed {
            job,
            reason: s("reason")
                .map(|r| clip(&r, 100))
                .unwrap_or_else(|| "error".into()),
        },
        Topic::ThermalAlarm => ObsKind::ThermalAlarm {
            sensor: s("sensor").unwrap_or_else(|| ev.source.clone()),
            celsius: f("celsius").or_else(|| f("temp_c")).unwrap_or(0.0),
        },
        Topic::ScpiResponse => {
            let value = f("value")?;
            let (low, high) = (f("low")?, f("high")?);
            if value >= low && value <= high {
                return None; // in range: nothing worth keeping
            }
            ObsKind::InstrumentOutOfRange {
                instrument: s("instrument").unwrap_or_else(|| ev.source.clone()),
                quantity: s("quantity").unwrap_or_else(|| "reading".into()),
                value,
                low,
                high,
            }
        }
        Topic::TransferComplete => ObsKind::TaskDone {
            task: s("name").unwrap_or_else(|| "transfer".into()),
            secs: n("secs").unwrap_or(0),
            ok: true,
        },
        Topic::TransferFail => ObsKind::TaskDone {
            task: s("name").unwrap_or_else(|| "transfer".into()),
            secs: n("secs").unwrap_or(0),
            ok: false,
        },
        Topic::FileEdit | Topic::FileCreate | Topic::FileDelete => {
            // Only changes from outside tools are interesting.
            if p.get("external").and_then(Value::as_bool) != Some(true) {
                return None;
            }
            ObsKind::FileChangedExternally {
                path: s("path")?,
                tool: s("tool"),
            }
        }
        _ => return None,
    };
    Some((kind, subject))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(topic: Topic, payload: Value) -> Event {
        Event {
            event_id: Default::default(),
            topic,
            timestamp_us: 0,
            source: "test".into(),
            payload,
        }
    }

    #[test]
    fn disabled_sources_record_nothing() {
        let mut r = SourceRegistry::new();
        let now = Now::new(1000, 0);
        assert!(r.observe(ObsKind::FlashOk, "proj", now).is_none());
        assert!(r.recent(now, 0).is_empty());
        r.set_enabled(SourceKind::Build, true);
        assert!(r.observe(ObsKind::FlashOk, "proj", now).is_some());
        assert_eq!(r.recent(now, 0).len(), 1);
        r.set_enabled(SourceKind::Build, false);
        assert!(r.recent(now, 0).is_empty(), "disable purges");
        assert_eq!(r.enabled(), vec![]);
    }

    #[test]
    fn retention_and_coalescing() {
        let mut r = SourceRegistry::new();
        r.set_enabled(SourceKind::Printer, true);
        r.set_retention(SourceKind::Printer, 600);
        let now = Now::new(10_000, 0);
        for pct in [10, 20, 30] {
            r.observe(
                ObsKind::PrintProgress {
                    job: "lid".into(),
                    percent: pct,
                },
                "mk4",
                now,
            );
        }
        let rec = r.recent(now, 0);
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].summary, "Print lid at 30%");
        assert!(r.recent(now.plus(601), 0).is_empty());
    }

    #[test]
    fn serial_lines_summarised_not_stored() {
        let mut r = SourceRegistry::new();
        r.set_enabled(SourceKind::Serial, true);
        let now = Now::new(5, 0);
        let line = "Guru Meditation Error: Core 1 panic'ed (LoadProhibited) token=hunter2";
        let o = r
            .ingest_event(
                &ev(
                    Topic::SerialData,
                    json!({"port":"/dev/ttyUSB0","line":line}),
                ),
                now,
            )
            .unwrap();
        assert_eq!(
            o.summary,
            "/dev/ttyUSB0: crash (Guru Meditation) seen in serial output"
        );
        let stored = serde_json::to_string(&r).unwrap();
        assert!(!stored.contains("hunter2") && !stored.contains("LoadProhibited"));
        assert!(r
            .ingest_event(&ev(Topic::SerialData, json!({"line":"hello world"})), now)
            .is_none());
    }

    #[test]
    fn event_mapping() {
        let (k, _) = from_event(&ev(
            Topic::CompileSuccess,
            json!({"project":"rover","duration_ms":42_000,"warnings":2}),
        ))
        .unwrap();
        assert_eq!(k.summary(), "Build passed in 42 s; 2 warnings");
        assert!(from_event(&ev(
            Topic::ScpiResponse,
            json!({"value":3.3,"low":3.0,"high":3.6})
        ))
        .is_none());
        let (k, _) = from_event(&ev(
            Topic::ScpiResponse,
            json!({"instrument":"DMM","quantity":"V","value":4.1,"low":3.0,"high":3.6}),
        ))
        .unwrap();
        assert_eq!(k.urgency(), Urgency::High);
        assert!(from_event(&ev(Topic::FileEdit, json!({"path":"a.c"}))).is_none());
        assert!(from_event(&ev(Topic::FileEdit, json!({"path":"a.c","external":true}))).is_some());
        assert!(from_event(&ev(Topic::VcsCommit, json!({}))).is_none());
    }
}
