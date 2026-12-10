//! Circuits for makers: lay a circuit out on a virtual breadboard, see it as
//! a schematic, convert it to a 2-layer PCB, check it and export it, by hand
//! or by AI through typed ops. Every part, wire, symbol, trace and via is
//! tagged with who made it ([`Origin`]: you, an AI model, or a tool).
//!
//! * [`library`]: typed part library (breadboard graphic, symbol, footprint, electrical data).
//! * [`breadboard`]: full/half/mini boards with real tie-point connectivity.
//! * [`netlist`]: the shared netlist derived from every view, shorts, unrouted connections.
//! * [`erc`] / [`drc`]: electrical and design rule checks.
//! * [`schematic`]: deterministic layout and wire/label generation.
//! * [`pcb`] / [`router`]: breadboard → PCB placement and a grid maze router.
//! * [`export`]: KiCad (.kicad_sch/.kicad_pcb/.net), Gerber + Excellon, pick and place,
//!   BOM, Specctra DSN, SVG/PNG snapshots, Markdown wiring blocks.
//! * [`ops`]: typed edits for people and models; [`autobb`]: auto breadboard.
//! * [`store`]: `circuits/<name>.circuit.json` files.
//!
//! See `docs/circuits.md`.

pub mod api;
pub mod autobb;
pub mod breadboard;
pub mod drc;
pub mod erc;
pub mod export;
pub mod font;
pub mod geom;
pub mod import;
pub mod library;
pub mod model;
pub mod netlist;
pub mod ops;
pub mod origin;
mod parts;
pub mod pcb;
pub mod place;
pub mod router;
pub mod schematic;
pub mod store;
pub mod summary;
pub mod units;
pub mod views;

pub use model::{Circuit, Layer, PinRef, SCHEMA_VERSION};
pub use netlist::Netlist;
pub use ops::{apply_all, ops_schema, ApplyReport, Op, OpResult};
pub use origin::{Origin, OriginSummary};

use serde::{Deserialize, Serialize};

/// The three editable views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Breadboard,
    Schematic,
    Pcb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// An ERC or DRC finding.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Issue {
    /// Stable code: "short", "led_no_resistor", "clearance", "unrouted"…
    pub code: String,
    pub severity: Severity,
    pub message: String,
    /// Parts or pins to highlight ("U1", "U1.34").
    pub at: Vec<String>,
    /// Nets involved.
    pub nets: Vec<String>,
    /// Board position for DRC markers (mm).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos: Option<geom::P>,
}

impl Issue {
    pub fn new(code: &str, severity: Severity, message: String) -> Issue {
        Issue {
            code: code.into(),
            severity,
            message,
            at: vec![],
            nets: vec![],
            pos: None,
        }
    }
    pub fn at(mut self, at: impl IntoIterator<Item = String>) -> Issue {
        self.at.extend(at);
        self
    }
    pub fn nets(mut self, nets: impl IntoIterator<Item = String>) -> Issue {
        self.nets.extend(nets);
        self
    }
    pub fn pos(mut self, p: geom::P) -> Issue {
        self.pos = Some(p);
        self
    }
}

/// A rejected op, with the nearest valid names.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpError {
    pub message: String,
    pub suggestions: Vec<String>,
}

impl OpError {
    pub fn new(message: impl Into<String>, suggestions: Vec<String>) -> OpError {
        OpError {
            message: message.into(),
            suggestions,
        }
    }
    pub fn msg(message: impl Into<String>) -> OpError {
        OpError {
            message: message.into(),
            suggestions: vec![],
        }
    }
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)?;
        if !self.suggestions.is_empty() {
            write!(f, "; did you mean: {}?", self.suggestions.join(", "))?;
        }
        Ok(())
    }
}

impl std::error::Error for OpError {}

impl Circuit {
    pub fn netlist(&self) -> Netlist {
        netlist::derive(self)
    }
    pub fn erc(&self) -> Vec<Issue> {
        erc::check(self)
    }
    pub fn drc(&self) -> Vec<Issue> {
        drc::check(self)
    }
    pub fn summary(&self) -> String {
        summary::circuit_summary(self)
    }
    pub fn origin_summary(&self) -> OriginSummary {
        origin::summarize(self)
    }
    pub fn breadboard_view(&self) -> views::BreadboardModel {
        views::breadboard(self)
    }
    pub fn schematic_view(&self) -> views::SchematicModel {
        views::schematic(self)
    }
    pub fn pcb_view(&self) -> views::PcbModel {
        views::pcb(self)
    }
    /// Apply one op as `actor` (who made the change; never taken from the op).
    pub fn apply(&mut self, op: Op, actor: &Origin) -> Result<OpResult, OpError> {
        ops::apply(self, op, actor)
    }
    /// Parse and apply one JSON op.
    pub fn apply_json(
        &mut self,
        v: serde_json::Value,
        actor: &Origin,
    ) -> Result<OpResult, OpError> {
        let op = ops::parse_op(v)?;
        self.apply(op, actor)
    }
}
