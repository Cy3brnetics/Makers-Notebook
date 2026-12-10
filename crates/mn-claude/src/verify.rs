//! Self-hosting roadmap S4/S6: is a run verified?
//!
//! After a run the project's configured checks can be run (by the user,
//! or automatically). Their outcome is stored with the run together with
//! a fingerprint of the project taken just before the checks started
//! (`baseline::fingerprint`). A run is **verified** only when every check
//! configured now has passed in that outcome and the project is still in
//! the state the checks saw. Anything else is said plainly.

use serde::{Deserialize, Serialize};

/// Diagnostics kept per check, and per outcome.
pub const MAX_DIAGNOSTICS: usize = 30;
pub const MAX_CHECKS: usize = 32;
const MAX_MESSAGE: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diag {
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub column: Option<u32>,
}

/// One check's result as kept with a run (`mn_checks::CheckResult`, shortened).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckBrief {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// passed | failed | timed_out | cancelled | error
    pub status: String,
    #[serde(default)]
    pub errors: u32,
    #[serde(default)]
    pub warnings: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub diagnostics: Vec<Diag>,
    /// Why it timed out or could not run.
    #[serde(default)]
    pub error: Option<String>,
}

impl CheckBrief {
    pub fn passed(&self) -> bool {
        self.status == "passed"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksOutcome {
    pub started_ms: u64,
    pub finished_ms: u64,
    /// The project's state just before the checks started.
    pub fingerprint: String,
    pub results: Vec<CheckBrief>,
}

/// Shorten what the UI sent so a run's record stays small, and drop
/// anything that is not a result.
pub fn clean(mut results: Vec<CheckBrief>) -> Vec<CheckBrief> {
    let clip = |s: &str, n: usize| crate::events::clip(s, n);
    results.retain(|r| !r.id.is_empty() && r.id.len() <= 64);
    results.truncate(MAX_CHECKS);
    for r in &mut results {
        r.label = clip(&r.label, 100);
        r.status = clip(&r.status, 20);
        r.error = r.error.as_deref().map(|e| clip(e, MAX_MESSAGE));
        // Errors first: they are what a failed check is about.
        r.diagnostics.sort_by_key(|d| d.severity != "error");
        r.diagnostics.truncate(MAX_DIAGNOSTICS);
        for d in &mut r.diagnostics {
            d.message = clip(&d.message, MAX_MESSAGE);
            d.severity = clip(&d.severity, 20);
            d.file = d.file.as_deref().map(|f| clip(f, 400));
        }
    }
    results
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Every configured check passed after the run's last change, and
    /// nothing has changed since.
    Verified,
    /// At least one configured check did not pass.
    ChecksFailed,
    NotVerified,
    NoChecks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Verification {
    pub status: Status,
    /// One sentence: why.
    pub reason: String,
    /// Configured checks that did not pass.
    pub failed: Vec<String>,
    /// Configured checks with no result.
    pub missing: Vec<String>,
    /// The project is not as the checks saw it.
    pub changed_since: bool,
}

fn list(ids: &[String]) -> String {
    ids.join(", ")
}

/// Decide a run's status. `configured` are the ids of the project's checks
/// now; `finished_ms` is when the run ended (`None` while it is running);
/// `now` is the project's fingerprint now (`None` when it cannot be taken).
pub fn verify(configured: &[String], finished_ms: Option<u64>, outcome: Option<&ChecksOutcome>, now: Option<&str>) -> Verification {
    let v = |status, reason: &str| Verification { status, reason: reason.to_string(), failed: Vec::new(), missing: Vec::new(), changed_since: false };
    if configured.is_empty() {
        return v(Status::NoChecks, "No checks are configured for this project, so a run cannot be verified. Add some in the Checks column.");
    }
    let Some(finished) = finished_ms else {
        return v(Status::NotVerified, "The run is still in progress.");
    };
    let Some(o) = outcome.filter(|o| o.started_ms >= finished) else {
        return v(Status::NotVerified, "The checks have not been run since this run finished.");
    };
    let result = |id: &String| o.results.iter().find(|r| &r.id == id);
    let failed: Vec<String> = configured.iter().filter(|id| result(id).is_some_and(|r| !r.passed())).cloned().collect();
    let missing: Vec<String> = configured.iter().filter(|id| result(id).is_none()).cloned().collect();
    let changed_since = now != Some(o.fingerprint.as_str());
    let (status, reason) = if !failed.is_empty() {
        let tail = if changed_since { " The project has changed since; run them again." } else { "" };
        (Status::ChecksFailed, format!("{} of {} checks failed: {}.{tail}", failed.len(), configured.len(), list(&failed)))
    } else if !missing.is_empty() {
        (Status::NotVerified, format!("Not every configured check was run: {} missing.", list(&missing)))
    } else if changed_since {
        (Status::NotVerified, "All checks passed, but the project has changed since they ran. Run them again.".to_string())
    } else {
        (Status::Verified, format!("{} passed after this run, and nothing has changed since.", if configured.len() == 1 { "The check".to_string() } else { format!("All {} checks", configured.len()) }))
    };
    Verification { status, reason, failed, missing, changed_since }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief(id: &str, status: &str) -> CheckBrief {
        CheckBrief { id: id.into(), label: String::new(), status: status.into(), errors: 0, warnings: 0, duration_ms: 5, diagnostics: Vec::new(), error: None }
    }

    fn outcome(results: &[(&str, &str)]) -> ChecksOutcome {
        ChecksOutcome { started_ms: 2_000, finished_ms: 3_000, fingerprint: "f1".into(), results: results.iter().map(|(i, s)| brief(i, s)).collect() }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn verified_needs_every_configured_check_passed_on_the_unchanged_project() {
        let o = outcome(&[("check", "passed"), ("test", "passed")]);
        let v = verify(&ids(&["check", "test"]), Some(1_000), Some(&o), Some("f1"));
        assert_eq!(v.status, Status::Verified);
        assert_eq!(v.reason, "All 2 checks passed after this run, and nothing has changed since.");
        assert!(v.failed.is_empty() && v.missing.is_empty() && !v.changed_since);
        assert!(verify(&ids(&["check"]), Some(1_000), Some(&o), Some("f1")).reason.starts_with("The check passed"));
    }

    #[test]
    fn a_change_after_the_checks_takes_the_mark_away() {
        let o = outcome(&[("check", "passed")]);
        for now in [Some("f2"), None] {
            let v = verify(&ids(&["check"]), Some(1_000), Some(&o), now);
            assert_eq!((v.status, v.changed_since), (Status::NotVerified, true));
            assert!(v.reason.contains("changed since"));
        }
    }

    #[test]
    fn any_failing_check_is_checks_failed_whatever_else_holds() {
        for bad in ["failed", "timed_out", "cancelled", "error"] {
            let o = outcome(&[("check", "passed"), ("test", bad)]);
            let v = verify(&ids(&["check", "test", "lint"]), Some(1_000), Some(&o), Some("f1"));
            assert_eq!(v.status, Status::ChecksFailed, "{bad}");
            assert_eq!((v.failed, v.missing), (ids(&["test"]), ids(&["lint"])));
            assert_eq!(v.reason, "1 of 3 checks failed: test.");
        }
        let o = outcome(&[("test", "failed")]);
        assert!(verify(&ids(&["test"]), Some(1_000), Some(&o), Some("other")).reason.ends_with("run them again."));
    }

    #[test]
    fn a_check_added_since_or_left_out_means_not_verified() {
        let o = outcome(&[("check", "passed")]);
        let v = verify(&ids(&["check", "test"]), Some(1_000), Some(&o), Some("f1"));
        assert_eq!((v.status, v.missing), (Status::NotVerified, ids(&["test"])));
        // A check that was removed from the config no longer counts.
        let o = outcome(&[("check", "passed"), ("gone", "failed")]);
        assert_eq!(verify(&ids(&["check"]), Some(1_000), Some(&o), Some("f1")).status, Status::Verified);
    }

    #[test]
    fn no_outcome_old_outcome_running_and_no_checks() {
        let c = ids(&["check"]);
        assert_eq!(verify(&c, Some(1_000), None, Some("f1")).status, Status::NotVerified);
        assert_eq!(verify(&c, None, Some(&outcome(&[("check", "passed")])), Some("f1")).reason, "The run is still in progress.");
        // Checks that started before the run ended say nothing about its result.
        let v = verify(&c, Some(2_500), Some(&outcome(&[("check", "passed")])), Some("f1"));
        assert_eq!((v.status, v.reason.as_str()), (Status::NotVerified, "The checks have not been run since this run finished."));
        let v = verify(&[], Some(1_000), Some(&outcome(&[("check", "passed")])), Some("f1"));
        assert_eq!(v.status, Status::NoChecks);
        assert_eq!(serde_json::to_value(v.status).unwrap(), "no_checks");
        assert_eq!(serde_json::to_value(Status::ChecksFailed).unwrap(), "checks_failed");
    }

    #[test]
    fn results_from_the_ui_are_shortened_errors_first() {
        let mut b = brief("test", "failed");
        b.diagnostics = (0..MAX_DIAGNOSTICS + 5).map(|i| Diag { severity: "warning".into(), message: format!("w{i}"), file: Some("src/a.rs".into()), line: Some(i as u32), column: None }).collect();
        b.diagnostics.push(Diag { severity: "error".into(), message: "x".repeat(MAX_MESSAGE + 50), file: None, line: None, column: None });
        let mut many = vec![b, brief("", "passed"), brief(&"i".repeat(80), "passed")];
        many.extend((0..40).map(|i| brief(&format!("c{i}"), "passed")));
        let out = clean(many);
        assert_eq!(out.len(), MAX_CHECKS);
        assert_eq!(out[0].diagnostics.len(), MAX_DIAGNOSTICS);
        assert_eq!(out[0].diagnostics[0].severity, "error");
        assert!(out[0].diagnostics[0].message.ends_with("(50 more characters)"));
        assert_eq!(out[1].id, "c0");
        // Old records without the optional fields still load.
        let r: CheckBrief = serde_json::from_str(r#"{"id":"a","status":"passed"}"#).unwrap();
        assert!(r.passed() && r.diagnostics.is_empty());
    }
}
