//! What the editor shows for one flow: the file, the effective grants
//! (file ∩ this machine's ledger), capabilities the file claims but this
//! machine never granted, the capability report and the problems.

use crate::caps::{self, Capability, CapabilityReport};
use crate::catalog::ToolMeta;
use crate::grants::Ledger;
use crate::model::Flow;
use crate::validate::{validate, Problem, ValidateCtx};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlowView {
    pub path: String,
    pub flow: Flow,
    pub effective: Vec<Capability>,
    pub requested: Vec<Capability>,
    pub changed_since_grant: bool,
    pub report: CapabilityReport,
    pub problems: Vec<Problem>,
}

/// Build the view (`project`: the project root as the ledger keys it).
pub fn build(project: &str, path: &str, flow: Flow, ledger: &Ledger, tools: &[ToolMeta]) -> FlowView {
    let effective = ledger.effective(project, &flow);
    let report = caps::report(&flow, &effective, tools);
    let problems = validate(&flow, &ValidateCtx::with_tools(tools.to_vec()).granted(effective.clone()));
    FlowView {
        path: path.to_string(),
        requested: ledger.requested(project, &flow).into_iter().collect(),
        changed_since_grant: ledger.changed_since_grant(project, &flow),
        effective: effective.into_iter().collect(),
        report,
        problems,
        flow,
    }
}
