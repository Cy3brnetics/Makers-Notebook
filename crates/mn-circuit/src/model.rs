//! The circuit document (`circuits/<name>.circuit.json`): parts with their
//! placement in each view, breadboard wires, schematic wires and labels, the
//! PCB (outline, rules, traces, vias, pours) and logical connections. Every
//! element carries an [`Origin`]. Serialisation is deterministic: parts in
//! natural reference order, everything else in id order, pretty JSON.

use crate::breadboard::{BoardKind, Layout};
use crate::geom::P;
use crate::library::{library, PartDef};
use crate::Origin;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 1;

/// A pin of a placed part: "U1.34" (pin number, not name).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PinRef {
    pub part: String,
    pub pin: String,
}

impl PinRef {
    pub fn new(part: &str, pin: &str) -> PinRef {
        PinRef {
            part: part.into(),
            pin: pin.into(),
        }
    }
    pub fn parse(s: &str) -> Option<PinRef> {
        let (a, b) = s.split_once('.')?;
        (!a.is_empty() && !b.is_empty()).then(|| PinRef::new(a.trim(), b.trim()))
    }
}

impl std::fmt::Display for PinRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.part, self.pin)
    }
}

impl Serialize for PinRef {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for PinRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        PinRef::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("\"{s}\" is not REF.PIN")))
    }
}

impl PartialOrd for PinRef {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for PinRef {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        natural_cmp(&self.part, &o.part).then(natural_cmp(&self.pin, &o.pin))
    }
}

/// "R2" < "R10"; digits compare as numbers.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(String, u64)> {
        let mut out = Vec::new();
        let mut text = String::new();
        let mut num = String::new();
        for c in s.chars() {
            if c.is_ascii_digit() {
                num.push(c);
            } else {
                if !num.is_empty() {
                    out.push((std::mem::take(&mut text), num.parse().unwrap_or(0)));
                    num.clear();
                }
                text.push(c);
            }
        }
        out.push((text, num.parse().unwrap_or(0)));
        out
    };
    key(a).cmp(&key(b)).then(a.cmp(b))
}

/// A breadboard wire end: a hole ("bb1:a12") or a part pin ("U1.21").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Hole { board: String, hole: String },
    Pin(PinRef),
}

impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            End::Hole { board, hole } => write!(f, "{board}:{hole}"),
            End::Pin(p) => write!(f, "{p}"),
        }
    }
}

impl End {
    pub fn parse(s: &str) -> Option<End> {
        if let Some((b, h)) = s.split_once(':') {
            return Some(End::Hole {
                board: b.trim().into(),
                hole: h.trim().to_ascii_lowercase(),
            });
        }
        PinRef::parse(s).map(End::Pin)
    }
}

impl Serialize for End {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for End {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        End::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("\"{s}\" is neither BOARD:HOLE nor REF.PIN"))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BbPlace {
    /// World position of pin 1, in pitches.
    pub x: f64,
    pub y: f64,
    /// 0, 90, 180, 270 (counter-clockwise).
    pub rot: i32,
    /// Lead span of two-lead parts (pin 2 at (span, 0) before rotation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchPlace {
    /// Symbol origin, mm (y down, KiCad sheet coordinates).
    pub x: f64,
    pub y: f64,
    pub rot: i32,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Origin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    Top,
    Bottom,
}

impl Layer {
    pub fn kicad(self) -> &'static str {
        match self {
            Layer::Top => "F.Cu",
            Layer::Bottom => "B.Cu",
        }
    }
    pub fn other(self) -> Layer {
        match self {
            Layer::Top => Layer::Bottom,
            Layer::Bottom => Layer::Top,
        }
    }
    pub fn idx(self) -> usize {
        match self {
            Layer::Top => 0,
            Layer::Bottom => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PcbPlace {
    /// Footprint origin, mm from the board's top-left corner (y down).
    pub x: f64,
    pub y: f64,
    /// Degrees, counter-clockwise (KiCad).
    pub rot: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Origin>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    #[serde(rename = "ref")]
    pub reference: String,
    /// Library id.
    pub part: String,
    #[serde(default)]
    pub value: String,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Origin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bb: Option<BbPlace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sch: Option<SchPlace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcb: Option<PcbPlace>,
    /// Free properties, e.g. "sku" to match the inventory.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, String>,
}

impl Part {
    pub fn def(&self) -> &'static PartDef {
        library()
            .get(&self.part)
            .unwrap_or_else(|| library().get("dip-8").unwrap())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub id: String,
    pub kind: BoardKind,
    pub x: f64,
    pub y: f64,
    /// Full boards: rails split in the middle (default true).
    #[serde(default)]
    pub split_rails: bool,
    pub origin: Origin,
}

impl Board {
    pub fn layout(&self) -> Layout {
        Layout::new(self.kind, self.split_rails)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BbWire {
    pub id: String,
    pub a: End,
    pub b: End,
    pub color: String,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Origin>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BreadboardView {
    #[serde(default)]
    pub boards: Vec<Board>,
    #[serde(default)]
    pub wires: Vec<BbWire>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchWire {
    pub id: String,
    pub a: PinRef,
    pub b: PinRef,
    /// Bend points between the two pins, mm.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pts: Vec<P>,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchLabel {
    pub id: String,
    /// Net name; labels with the same name are connected.
    pub net: String,
    /// The pin the label hangs on (a short stub joins them).
    pub pin: PinRef,
    pub at: P,
    /// Drawn as a power symbol (GND, 3V3…).
    #[serde(default, skip_serializing_if = "is_false")]
    pub power: bool,
    pub origin: Origin,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SchematicView {
    #[serde(default)]
    pub wires: Vec<SchWire>,
    #[serde(default)]
    pub labels: Vec<SchLabel>,
}

/// Design rules (defaults suit JLCPCB-style 2-layer hobby boards).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub clearance: f64,
    pub signal_width: f64,
    pub power_width: f64,
    pub via_diameter: f64,
    pub via_drill: f64,
    pub min_width: f64,
    pub min_drill: f64,
    pub min_annular: f64,
    pub edge_clearance: f64,
    pub mask_expansion: f64,
    /// Nets to treat as power besides the automatic ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub power_nets: Vec<String>,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            clearance: 0.2,
            signal_width: 0.25,
            power_width: 0.5,
            via_diameter: 0.6,
            via_drill: 0.3,
            min_width: 0.15,
            min_drill: 0.3,
            min_annular: 0.13,
            edge_clearance: 0.5,
            mask_expansion: 0.05,
            power_nets: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    pub w: f64,
    pub h: f64,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    pub id: String,
    #[serde(default)]
    pub net: String,
    pub layer: Layer,
    pub w: f64,
    pub pts: Vec<P>,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Via {
    pub id: String,
    #[serde(default)]
    pub net: String,
    pub at: P,
    pub d: f64,
    pub drill: f64,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pour {
    pub id: String,
    pub net: String,
    pub layer: Layer,
    pub origin: Origin,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PcbView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<Outline>,
    #[serde(default)]
    pub rules: Rules,
    #[serde(default)]
    pub traces: Vec<Trace>,
    #[serde(default)]
    pub vias: Vec<Via>,
    #[serde(default)]
    pub pours: Vec<Pour>,
}

/// A connection made without drawing it (ops `connect`): ratsnest in every view until drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub a: PinRef,
    pub b: PinRef,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Circuit {
    pub schema_version: u32,
    pub name: String,
    /// Bumped by every applied batch of ops.
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub parts: Vec<Part>,
    #[serde(default)]
    pub breadboard: BreadboardView,
    #[serde(default)]
    pub schematic: SchematicView,
    #[serde(default)]
    pub pcb: PcbView,
    #[serde(default)]
    pub links: Vec<Link>,
}

fn id_num(id: &str) -> (String, u64) {
    let d = id.find(|c: char| c.is_ascii_digit()).unwrap_or(id.len());
    (id[..d].to_string(), id[d..].parse().unwrap_or(0))
}

impl Circuit {
    pub fn new(name: &str) -> Circuit {
        Circuit {
            schema_version: SCHEMA_VERSION,
            name: name.into(),
            rev: 0,
            parts: vec![],
            breadboard: Default::default(),
            schematic: Default::default(),
            pcb: Default::default(),
            links: vec![],
        }
    }

    pub fn part(&self, r: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.reference == r)
    }
    pub fn part_mut(&mut self, r: &str) -> Option<&mut Part> {
        self.parts.iter_mut().find(|p| p.reference == r)
    }
    pub fn board(&self, id: &str) -> Option<&Board> {
        self.breadboard.boards.iter().find(|b| b.id == id)
    }

    /// Next free id with a prefix among ids in use: "w" → "w7".
    pub fn next_id<'a>(prefix: &str, used: impl Iterator<Item = &'a str>) -> String {
        let n = used
            .filter_map(|u| {
                let (p, n) = id_num(u);
                (p == prefix).then_some(n)
            })
            .max()
            .unwrap_or(0);
        format!("{prefix}{}", n + 1)
    }

    /// Next free reference for a prefix: "R" → "R3".
    pub fn next_ref(&self, prefix: &str) -> String {
        Self::next_id(prefix, self.parts.iter().map(|p| p.reference.as_str()))
    }

    /// The KiCad pad number of a pin.
    pub fn pad_of(&self, p: &PinRef) -> Option<String> {
        self.part(&p.part)?.def().pin(&p.pin).map(|x| x.pad.clone())
    }

    /// Put everything in canonical order.
    pub fn normalize(&mut self) {
        self.parts
            .sort_by(|a, b| natural_cmp(&a.reference, &b.reference));
        let by_id = |a: &str, b: &str| natural_cmp(a, b);
        self.breadboard.boards.sort_by(|a, b| by_id(&a.id, &b.id));
        self.breadboard.wires.sort_by(|a, b| by_id(&a.id, &b.id));
        self.schematic.wires.sort_by(|a, b| by_id(&a.id, &b.id));
        self.schematic.labels.sort_by(|a, b| by_id(&a.id, &b.id));
        self.pcb.traces.sort_by(|a, b| by_id(&a.id, &b.id));
        self.pcb.vias.sort_by(|a, b| by_id(&a.id, &b.id));
        self.pcb.pours.sort_by(|a, b| by_id(&a.id, &b.id));
    }

    pub fn to_json(&self) -> String {
        let mut c = self.clone();
        c.normalize();
        let v = serde_json::to_value(&c).expect("circuit serialises");
        serde_json::to_string_pretty(&round_json(v)).expect("json") + "\n"
    }

    pub fn from_json(text: &str) -> Result<Circuit, String> {
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("not a circuit file: {e}"))?;
        let ver = v
            .get("schema_version")
            .and_then(|x| x.as_u64())
            .ok_or("not a circuit file: no schema_version")?;
        if ver > SCHEMA_VERSION as u64 {
            return Err(format!("this circuit was saved by a newer version (schema {ver}, this app reads up to {SCHEMA_VERSION})"));
        }
        let mut c: Circuit = serde_json::from_value(v).map_err(|e| format!("circuit file: {e}"))?;
        c.schema_version = SCHEMA_VERSION;
        for p in &c.parts {
            if library().get(&p.part).is_none() {
                return Err(format!("{}: unknown part \"{}\"", p.reference, p.part));
            }
        }
        c.normalize();
        Ok(c)
    }
}

/// Round floats to 0.001 so files diff cleanly.
fn round_json(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Number(n) if n.is_f64() => {
            let f = crate::geom::r3(n.as_f64().unwrap());
            if f.fract() == 0.0 && f.abs() < 1e15 {
                Value::from(f as i64)
            } else {
                Value::from(f)
            }
        }
        Value::Array(a) => Value::Array(a.into_iter().map(round_json).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, round_json(v))).collect()),
        x => x,
    }
}
