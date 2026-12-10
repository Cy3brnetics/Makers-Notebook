//! The part library: typed, hard-coded part definitions (breadboard graphic,
//! schematic symbol, footprint, electrical metadata, inventory SKU hints).
//! The data lives in `parts/`; every vendor pin map cites its source there.

use crate::geom::{Anchor, Prim, P};
use crate::units::ValueKind;
use crate::OpError;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Passive,
    Discrete,
    Indicator,
    Switch,
    Connector,
    Ic,
    Power,
    Module,
    Display,
    Audio,
    Storage,
    Motor,
    Thermal,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Passive => "Passives",
            Category::Discrete => "Transistors & diodes",
            Category::Indicator => "LEDs & buzzers",
            Category::Switch => "Switches & pots",
            Category::Connector => "Connectors",
            Category::Ic => "ICs",
            Category::Power => "Power",
            Category::Module => "Boards",
            Category::Display => "Displays",
            Category::Audio => "Audio",
            Category::Storage => "Storage",
            Category::Motor => "Motors & drivers",
            Category::Thermal => "Heat",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PinType {
    Input,
    Output,
    Bidirectional,
    PowerIn,
    PowerOut,
    Passive,
    NoConnect,
}

impl PinType {
    /// KiCad electrical type keyword.
    pub fn kicad(self) -> &'static str {
        match self {
            PinType::Input => "input",
            PinType::Output => "output",
            PinType::Bidirectional => "bidirectional",
            PinType::PowerIn => "power_in",
            PinType::PowerOut => "power_out",
            PinType::Passive => "passive",
            PinType::NoConnect => "no_connect",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PinDef {
    /// Unique within the part; what `R1.2` refers to.
    pub num: String,
    /// KiCad pad number (several pins may share one: the legs of a button).
    pub pad: String,
    pub name: String,
    /// Other names that resolve to this pin: silk labels, GPIO numbers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alias: Vec<String>,
    pub kind: PinType,
    /// Breadboard offset in 0.1 in pitches from pin 1 (canonical orientation); None = no leg.
    pub bb: Option<P>,
    /// Absolute maximum voltage the pin tolerates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v_max: Option<f64>,
    /// Level it drives when an output, or the supply voltage of a power output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v_out: Option<f64>,
    /// Current budget of a power output, mA.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub i_max_ma: Option<f64>,
    pub required: bool,
    /// Functions: i2c_sda, spi_sck, i2s_bclk, adc, strap, flash, …
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub func: Vec<String>,
    /// Pins with the same group are connected inside the part (module GNDs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Name for the net this pin powers: "GND", "3V3", "VBAT".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PadShape {
    Circle,
    Rect,
    Oval,
    RoundRect,
}

#[derive(Debug, Clone, Serialize)]
pub struct PadDef {
    /// "" for mechanical pads (no net).
    pub num: String,
    pub at: P,
    pub shape: PadShape,
    pub size: P,
    pub drill: Option<f64>,
    /// Pad's own rotation in degrees (KiCad convention).
    pub rot: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FootprintDef {
    /// KiCad library id, e.g. "Resistor_THT:R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal".
    pub kicad: String,
    pub pads: Vec<PadDef>,
    /// Silkscreen outline, footprint mm (y down).
    pub silk: Vec<Prim>,
    /// x0, y0, x1, y1 in footprint mm.
    pub courtyard: [f64; 4],
    pub smd: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymPin {
    pub pad: String,
    pub name: String,
    /// Connection point, KiCad symbol mm (y up).
    pub at: P,
    /// Direction from the connection point toward the body: 0 right, 90 up, 180 left, 270 down.
    pub dir: u16,
    pub len: f64,
    pub kind: PinType,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolDef {
    /// KiCad lib id ("Device:R", or "mn:<Name>" for module symbols).
    pub kicad: String,
    pub body: Vec<Prim>,
    pub pins: Vec<SymPin>,
    pub show_pin_names: bool,
    pub show_pin_numbers: bool,
    /// x0, y0, x1, y1 (y up) including pins.
    pub bbox: [f64; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyStyle {
    Resistor,
    Diode,
    Led,
    CapCeramic,
    CapElectrolytic,
    Transistor,
    Chip,
    Module,
    Box,
    Round,
    Header,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stretch {
    pub default: i32,
    pub min: i32,
    pub max: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct BbGraphic {
    pub style: BodyStyle,
    /// Body rectangle in pitches relative to pin 1 (canonical orientation).
    pub body: [f64; 4],
    pub color: String,
    pub label: String,
    /// Two-lead parts whose leads bend to any span (pin 2 at (span, 0)).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stretch: Option<Stretch>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartDef {
    pub id: String,
    pub name: String,
    pub category: Category,
    /// Reference prefix: R, C, D, Q, U, J, SW, M, BT…
    pub prefix: String,
    pub keywords: Vec<String>,
    pub description: String,
    pub value_kind: ValueKind,
    pub default_value: String,
    pub pins: Vec<PinDef>,
    pub bb: BbGraphic,
    pub symbol: SymbolDef,
    pub footprint: FootprintDef,
    /// Typical load current, mA (current budget check).
    pub est_ma: f64,
    /// Powered over its own USB (dev boards): power pins need not be wired.
    pub self_powered: bool,
    pub mcu: bool,
    /// Has on-board I2C pull-ups.
    pub i2c_pullups: bool,
    /// Wants a decoupling capacitor on its supply pins.
    pub needs_decoupling: bool,
    pub breadboard_friendly: bool,
    /// Hidden from the palette (all the header sizes).
    pub hidden: bool,
    /// Inventory SKU hints, best first; "{value}" is replaced.
    pub sku_hints: Vec<String>,
    /// Where the pin map comes from.
    pub source: String,
}

impl PartDef {
    pub fn pin(&self, num: &str) -> Option<&PinDef> {
        self.pins.iter().find(|p| p.num == num)
    }
    /// Pin by number, then exact name, then alias, then case-insensitive name/alias.
    pub fn find_pin(&self, key: &str) -> Option<&PinDef> {
        let k = key.trim();
        self.pin(k)
            .or_else(|| self.pins.iter().find(|p| p.name == k))
            .or_else(|| self.pins.iter().find(|p| p.alias.iter().any(|a| a == k)))
            .or_else(|| {
                self.pins.iter().find(|p| {
                    p.name.eq_ignore_ascii_case(k)
                        || p.alias.iter().any(|a| a.eq_ignore_ascii_case(k))
                })
            })
            .or_else(|| {
                // "Pin_3" / "3" style for connectors.
                k.strip_prefix("Pin_").and_then(|n| self.pin(n))
            })
    }
    /// Pin names (and aliases) for suggestions.
    pub fn pin_names(&self) -> Vec<String> {
        let mut v = Vec::new();
        for p in &self.pins {
            v.push(p.name.clone());
            v.extend(p.alias.iter().cloned());
            v.push(p.num.clone());
        }
        v.dedup();
        v
    }
    pub fn is_connector(&self) -> bool {
        self.category == Category::Connector
    }
    /// Internal connection key for a pin: same pad or same group.
    pub fn internal_key(&self, pin: &PinDef) -> String {
        match &pin.group {
            Some(g) => format!("g:{g}"),
            None => format!("p:{}", pin.pad),
        }
    }
}

pub struct Library {
    parts: Vec<PartDef>,
    by_id: BTreeMap<String, usize>,
}

static LIB: OnceLock<Library> = OnceLock::new();

pub fn library() -> &'static Library {
    LIB.get_or_init(|| {
        let mut parts = crate::parts::all();
        parts.sort_by(|a, b| a.id.cmp(&b.id));
        let by_id = parts
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), i))
            .collect();
        Library { parts, by_id }
    })
}

impl Library {
    pub fn get(&self, id: &str) -> Option<&PartDef> {
        self.by_id.get(id).map(|i| &self.parts[*i])
    }
    pub fn all(&self) -> impl Iterator<Item = &PartDef> {
        self.parts.iter()
    }
    /// Parts matching every word of the query (id, name, keywords, SKU hints, description), best first.
    pub fn search(&self, q: &str) -> Vec<&PartDef> {
        let words: Vec<String> = q
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let mut scored: Vec<(i32, &PartDef)> = self
            .parts
            .iter()
            .filter_map(|p| {
                let id = p.id.to_lowercase();
                let name = p.name.to_lowercase();
                let kw = p.keywords.join(" ").to_lowercase();
                let sku = p.sku_hints.join(" ").to_lowercase();
                let desc = p.description.to_lowercase();
                let mut score = 0;
                for w in &words {
                    let s = if id == *w {
                        100
                    } else if id.contains(w.as_str()) || name.contains(w.as_str()) {
                        20
                    } else if kw.split_whitespace().any(|k| k == w)
                        || sku.split_whitespace().any(|k| k == w)
                    {
                        30
                    } else if kw.contains(w.as_str()) || sku.contains(w.as_str()) {
                        10
                    } else if desc.contains(w.as_str()) {
                        3
                    } else {
                        return None;
                    };
                    score += s;
                }
                if p.hidden {
                    score -= 5;
                }
                Some((score, p))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
        scored.into_iter().map(|(_, p)| p).collect()
    }
    /// Exact id, or a keyword/SKU that names exactly one part; else an error with the nearest ids.
    pub fn resolve(&self, name: &str) -> Result<&PartDef, OpError> {
        let n = name.trim().to_lowercase();
        if let Some(p) = self.get(&n) {
            return Ok(p);
        }
        let exact: Vec<&PartDef> = self
            .parts
            .iter()
            .filter(|p| {
                p.keywords
                    .iter()
                    .chain(p.sku_hints.iter())
                    .any(|k| k.to_lowercase() == n)
            })
            .collect();
        if exact.len() == 1 {
            return Ok(exact[0]);
        }
        let ids: Vec<&str> = self
            .parts
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| p.id.as_str())
            .collect();
        let mut sugg = nearest(&n, ids.iter().copied());
        for p in self.search(&n).into_iter().take(3) {
            if !sugg.contains(&p.id) {
                sugg.push(p.id.clone());
            }
        }
        sugg.truncate(5);
        Err(OpError::new(format!("unknown part \"{name}\""), sugg))
    }
}

/// Levenshtein distance (chars).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Up to 3 candidates close to `word` (case- and space-insensitive).
pub fn nearest<'a>(word: &str, cands: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let norm = |s: &str| s.to_lowercase().replace([' ', '_', '-'], "");
    let w = norm(word);
    let mut v: Vec<(usize, String)> = cands
        .into_iter()
        .map(|c| {
            let n = norm(c);
            let d = if n == w {
                0
            } else if n.starts_with(&w) || w.starts_with(&n) {
                1
            } else {
                edit_distance(&w, &n)
            };
            (d, c.to_string())
        })
        .filter(|(d, c)| *d <= (c.len() / 3).max(2))
        .collect();
    v.sort();
    v.dedup_by(|a, b| a.1 == b.1);
    v.into_iter().take(3).map(|(_, c)| c).collect()
}

// ------------------------------------------------------------------ builders

pub(crate) fn pin(num: &str, name: &str, kind: PinType) -> PinDef {
    PinDef {
        num: num.into(),
        pad: num.into(),
        name: name.into(),
        alias: vec![],
        kind,
        bb: None,
        v_max: None,
        v_out: None,
        i_max_ma: None,
        required: false,
        func: vec![],
        group: None,
        net_hint: None,
        note: None,
    }
}

impl PinDef {
    pub(crate) fn alias(mut self, a: &[&str]) -> Self {
        self.alias.extend(a.iter().map(|s| s.to_string()));
        self
    }
    pub(crate) fn func(mut self, f: &[&str]) -> Self {
        self.func.extend(f.iter().map(|s| s.to_string()));
        self
    }
    pub(crate) fn vmax(mut self, v: f64) -> Self {
        self.v_max = Some(v);
        self
    }
    pub(crate) fn vout(mut self, v: f64) -> Self {
        self.v_out = Some(v);
        self
    }
    pub(crate) fn req(mut self) -> Self {
        self.required = true;
        self
    }
    pub(crate) fn group(mut self, g: &str) -> Self {
        self.group = Some(g.into());
        self
    }
    pub(crate) fn hint(mut self, h: &str) -> Self {
        self.net_hint = Some(h.into());
        self
    }
    pub(crate) fn imax(mut self, ma: f64) -> Self {
        self.i_max_ma = Some(ma);
        self
    }
    pub(crate) fn note(mut self, n: &str) -> Self {
        self.note = Some(n.into());
        self
    }
    pub(crate) fn pad(mut self, p: &str) -> Self {
        self.pad = p.into();
        self
    }
    pub(crate) fn at(mut self, x: f64, y: f64) -> Self {
        self.bb = Some([x, y]);
        self
    }
}

/// Logic I/O with an absolute maximum and drive level.
pub(crate) fn io(num: &str, name: &str, vmax: f64, vout: f64) -> PinDef {
    pin(num, name, PinType::Bidirectional).vmax(vmax).vout(vout)
}
pub(crate) fn inp(num: &str, name: &str, vmax: f64) -> PinDef {
    pin(num, name, PinType::Input).vmax(vmax)
}
pub(crate) fn out(num: &str, name: &str, vmax: f64, vout: f64) -> PinDef {
    pin(num, name, PinType::Output).vmax(vmax).vout(vout)
}
pub(crate) fn pas(num: &str, name: &str) -> PinDef {
    pin(num, name, PinType::Passive)
}
pub(crate) fn pwr_in(num: &str, name: &str, vmax: f64) -> PinDef {
    pin(num, name, PinType::PowerIn).vmax(vmax)
}
pub(crate) fn pwr_out(num: &str, name: &str, hint: &str, v: f64, ma: f64) -> PinDef {
    pin(num, name, PinType::PowerOut)
        .vout(v)
        .hint(hint)
        .imax(ma)
        .vmax(v + 0.5)
}
/// Ground of a board that is a supply (dev board on USB, battery).
pub(crate) fn gnd_out(num: &str) -> PinDef {
    pin(num, "GND", PinType::PowerOut)
        .vout(0.0)
        .hint("GND")
        .group("GND")
}
/// Ground of a load.
pub(crate) fn gnd_in(num: &str) -> PinDef {
    pin(num, "GND", PinType::PowerIn)
        .hint("GND")
        .group("GND")
        .req()
}

pub(crate) fn pad(num: &str, x: f64, y: f64, shape: PadShape, size: f64, drill: f64) -> PadDef {
    PadDef {
        num: num.into(),
        at: [x, y],
        shape,
        size: [size, size],
        drill: Some(drill),
        rot: 0.0,
    }
}

/// THT pads at each pin's breadboard offset × 2.54 (modules on the 0.1 in grid).
pub(crate) fn grid_pads(pins: &[PinDef], size: f64, drill: f64) -> Vec<PadDef> {
    pins.iter()
        .filter_map(|p| {
            let [x, y] = p.bb?;
            Some(pad(
                &p.pad,
                x * 2.54,
                y * 2.54,
                if p.num == "1" {
                    PadShape::Rect
                } else {
                    PadShape::Circle
                },
                size,
                drill,
            ))
        })
        .collect()
}

/// Footprint with a courtyard around the pads (and an optional body), silk outline just inside it.
pub(crate) fn footprint(kicad: &str, pads: Vec<PadDef>, body: Option<[f64; 4]>) -> FootprintDef {
    let mut bb = crate::geom::bbox_of(pads.iter().flat_map(|p| {
        let h = [p.size[0].max(p.size[1]) / 2.0; 2];
        [
            [p.at[0] - h[0], p.at[1] - h[1]],
            [p.at[0] + h[0], p.at[1] + h[1]],
        ]
    }))
    .unwrap_or([0.0; 4]);
    if let Some(b) = body {
        bb = [
            bb[0].min(b[0]),
            bb[1].min(b[1]),
            bb[2].max(b[2]),
            bb[3].max(b[3]),
        ];
    }
    let m = 0.25;
    let court = [bb[0] - m, bb[1] - m, bb[2] + m, bb[3] + m];
    let s = 0.12;
    let silk = vec![Prim::Rect {
        a: [court[0] + s, court[1] + s],
        b: [court[2] - s, court[3] - s],
        w: 0.12,
        fill: false,
    }];
    let smd = pads.iter().all(|p| p.drill.is_none());
    FootprintDef {
        kicad: kicad.into(),
        pads,
        silk,
        courtyard: court.map(crate::geom::r3),
        smd,
    }
}

// ---------------------------------------------------------------- symbols

fn sp(pad: &str, name: &str, at: P, dir: u16, len: f64, kind: PinType) -> SymPin {
    SymPin {
        pad: pad.into(),
        name: name.into(),
        at,
        dir,
        len,
        kind,
    }
}

fn finish(
    kicad: &str,
    body: Vec<Prim>,
    pins: Vec<SymPin>,
    names: bool,
    numbers: bool,
) -> SymbolDef {
    let pts = body
        .iter()
        .flat_map(|b| b.points())
        .chain(pins.iter().map(|p| p.at));
    let bbox = crate::geom::bbox_of(pts).unwrap_or([0.0; 4]);
    SymbolDef {
        kicad: kicad.into(),
        body,
        pins,
        show_pin_names: names,
        show_pin_numbers: numbers,
        bbox,
    }
}

fn kind_of(pins: &[PinDef], pad: &str) -> PinType {
    pins.iter()
        .find(|p| p.pad == pad)
        .map(|p| p.kind)
        .unwrap_or(PinType::Passive)
}

/// Vertical two-terminal symbol: pad 1 on top, pad 2 at the bottom.
pub(crate) fn sym_two(kicad: &str, style: BodyStyle, pins: &[PinDef]) -> SymbolDef {
    let (p1, p2) = (
        pins[0].pad.clone(),
        pins.iter()
            .map(|p| p.pad.clone())
            .find(|p| *p != pins[0].pad)
            .unwrap_or_else(|| "2".into()),
    );
    let mut body = Vec::new();
    let mut len = 1.27;
    match style {
        BodyStyle::CapCeramic | BodyStyle::CapElectrolytic => {
            len = 3.048;
            body.push(Prim::Line {
                a: [-2.032, 0.762],
                b: [2.032, 0.762],
                w: 0.508,
            });
            body.push(Prim::Line {
                a: [-2.032, -0.762],
                b: [2.032, -0.762],
                w: 0.508,
            });
            if style == BodyStyle::CapElectrolytic {
                body.push(Prim::Text {
                    at: [-2.54, 2.0],
                    s: "+".into(),
                    size: 1.27,
                    anchor: Anchor::Middle,
                });
            }
        }
        BodyStyle::Round => body.push(Prim::Circle {
            c: [0.0, 0.0],
            r: 2.54,
            w: 0.254,
            fill: false,
        }),
        _ => body.push(Prim::Rect {
            a: [-1.016, -2.54],
            b: [1.016, 2.54],
            w: 0.254,
            fill: false,
        }),
    }
    let k1 = kind_of(pins, &p1);
    let k2 = kind_of(pins, &p2);
    let tip = 3.81;
    finish(
        kicad,
        body,
        vec![
            sp(&p1, &pins[0].name, [0.0, tip], 270, len, k1),
            sp(
                &p2,
                &pins
                    .iter()
                    .find(|p| p.pad == p2)
                    .map(|p| p.name.clone())
                    .unwrap_or_default(),
                [0.0, -tip],
                90,
                len,
                k2,
            ),
        ],
        false,
        false,
    )
}

/// Horizontal diode/LED: anode (pad 2) left, cathode (pad 1) right.
pub(crate) fn sym_diode(kicad: &str, led: bool) -> SymbolDef {
    let mut body = vec![
        Prim::Poly {
            pts: vec![[-1.27, 1.27], [1.27, 0.0], [-1.27, -1.27]],
            w: 0.254,
            fill: false,
            closed: true,
        },
        Prim::Line {
            a: [1.27, 1.27],
            b: [1.27, -1.27],
            w: 0.254,
        },
        Prim::Line {
            a: [-1.27, 0.0],
            b: [1.27, 0.0],
            w: 0.0,
        },
    ];
    if led {
        body.push(Prim::Line {
            a: [0.0, 1.778],
            b: [1.016, 2.794],
            w: 0.2,
        });
        body.push(Prim::Line {
            a: [1.016, 1.778],
            b: [2.032, 2.794],
            w: 0.2,
        });
    }
    finish(
        kicad,
        body,
        vec![
            sp("1", "K", [3.81, 0.0], 180, 2.54, PinType::Passive),
            sp("2", "A", [-3.81, 0.0], 0, 2.54, PinType::Passive),
        ],
        false,
        false,
    )
}

/// Three-terminal transistor: base/gate left, collector/drain top, emitter/source bottom.
pub(crate) fn sym_transistor(kicad: &str, pins: &[PinDef], fet: bool) -> SymbolDef {
    let find = |n: &[&str]| {
        pins.iter()
            .find(|p| n.contains(&p.name.as_str()))
            .map(|p| (p.pad.clone(), p.name.clone()))
            .unwrap()
    };
    let (b, bn) = find(&["B", "G"]);
    let (c, cn) = find(&["C", "D"]);
    let (e, en) = find(&["E", "S"]);
    let mut body = vec![
        Prim::Circle {
            c: [0.635, 0.0],
            r: 2.794,
            w: 0.254,
            fill: false,
        },
        Prim::Line {
            a: [-0.635, 1.905],
            b: [-0.635, -1.905],
            w: 0.508,
        },
    ];
    if fet {
        body.push(Prim::Line {
            a: [-1.27, 1.27],
            b: [-1.27, -1.27],
            w: 0.254,
        });
        body.push(Prim::Line {
            a: [-0.635, 1.27],
            b: [2.54, 1.27],
            w: 0.254,
        });
        body.push(Prim::Line {
            a: [-0.635, -1.27],
            b: [2.54, -1.27],
            w: 0.254,
        });
        body.push(Prim::Line {
            a: [2.54, 1.27],
            b: [2.54, 2.54],
            w: 0.254,
        });
        body.push(Prim::Line {
            a: [2.54, -1.27],
            b: [2.54, -2.54],
            w: 0.254,
        });
    } else {
        body.push(Prim::Line {
            a: [-0.635, 0.635],
            b: [2.54, 2.54],
            w: 0.254,
        });
        body.push(Prim::Line {
            a: [-0.635, -0.635],
            b: [2.54, -2.54],
            w: 0.254,
        });
    }
    let k = |pad: &str| kind_of(pins, pad);
    finish(
        kicad,
        body,
        vec![
            sp(&b, &bn, [-5.08, 0.0], 0, 4.445, k(&b)),
            sp(&c, &cn, [2.54, 5.08], 270, 2.54, k(&c)),
            sp(&e, &en, [2.54, -5.08], 90, 2.54, k(&e)),
        ],
        false,
        false,
    )
}

/// Push button: two pads.
pub(crate) fn sym_button(kicad: &str) -> SymbolDef {
    let body = vec![
        Prim::Circle {
            c: [-2.032, 0.0],
            r: 0.508,
            w: 0.0,
            fill: false,
        },
        Prim::Circle {
            c: [2.032, 0.0],
            r: 0.508,
            w: 0.0,
            fill: false,
        },
        Prim::Line {
            a: [-2.54, 1.27],
            b: [2.54, 1.27],
            w: 0.254,
        },
        Prim::Line {
            a: [0.0, 1.27],
            b: [0.0, 3.048],
            w: 0.254,
        },
    ];
    finish(
        kicad,
        body,
        vec![
            sp("1", "1", [-5.08, 0.0], 0, 2.54, PinType::Passive),
            sp("2", "2", [5.08, 0.0], 180, 2.54, PinType::Passive),
        ],
        false,
        false,
    )
}

pub(crate) fn sym_spdt(kicad: &str) -> SymbolDef {
    let body = vec![
        Prim::Circle {
            c: [-2.032, 0.0],
            r: 0.508,
            w: 0.0,
            fill: false,
        },
        Prim::Line {
            a: [-1.524, 0.254],
            b: [1.778, 1.778],
            w: 0.254,
        },
        Prim::Circle {
            c: [2.032, 2.54],
            r: 0.508,
            w: 0.0,
            fill: false,
        },
        Prim::Circle {
            c: [2.032, -2.54],
            r: 0.508,
            w: 0.0,
            fill: false,
        },
    ];
    finish(
        kicad,
        body,
        vec![
            sp("2", "COM", [-5.08, 0.0], 0, 2.54, PinType::Passive),
            sp("1", "A", [5.08, 2.54], 180, 2.54, PinType::Passive),
            sp("3", "B", [5.08, -2.54], 180, 2.54, PinType::Passive),
        ],
        false,
        false,
    )
}

pub(crate) fn sym_pot(kicad: &str) -> SymbolDef {
    let body = vec![
        Prim::Rect {
            a: [-1.016, -2.54],
            b: [1.016, 2.54],
            w: 0.254,
            fill: false,
        },
        Prim::Poly {
            pts: vec![[2.54, 0.0], [1.524, 0.508], [1.524, -0.508]],
            w: 0.0,
            fill: true,
            closed: true,
        },
    ];
    finish(
        kicad,
        body,
        vec![
            sp("1", "1", [0.0, 3.81], 270, 1.27, PinType::Passive),
            sp("2", "W", [3.81, 0.0], 180, 1.27, PinType::Passive),
            sp("3", "3", [0.0, -3.81], 90, 1.27, PinType::Passive),
        ],
        false,
        false,
    )
}

/// A box with pins on the left and right (in order, top to bottom) and on
/// the top and bottom (left to right). `None` leaves a gap.
pub(crate) fn sym_box(
    kicad: &str,
    pins: &[PinDef],
    left: &[Option<&str>],
    right: &[Option<&str>],
    top: &[&str],
    bottom: &[&str],
) -> SymbolDef {
    let by = |n: &str| {
        pins.iter()
            .find(|p| p.num == n)
            .unwrap_or_else(|| panic!("{kicad}: no pin {n}"))
    };
    let name_len = |ns: &[Option<&str>]| {
        ns.iter()
            .flatten()
            .map(|n| by(n).name.chars().count())
            .max()
            .unwrap_or(0)
    };
    let rows = left.len().max(right.len()).max(1);
    let cols = top.len().max(bottom.len());
    let mut w = ((name_len(left) + name_len(right)) as f64 * 1.0 + 3.0)
        .max(cols as f64 * 2.54 + 2.54)
        .max(7.62);
    w = (w / 5.08).ceil() * 5.08;
    let h = rows as f64 * 2.54 + 2.54;
    let (x0, x1) = (-w / 2.0, w / 2.0);
    let ytop = ((rows - 1) as f64) * 1.27 + 2.54;
    let ybot = ytop - h;
    let mut out = Vec::new();
    let y_of = |i: usize| ((rows - 1) as f64) * 1.27 - i as f64 * 2.54;
    for (i, n) in left.iter().enumerate() {
        if let Some(n) = n {
            let p = by(n);
            out.push(sp(&p.pad, &p.name, [x0 - 2.54, y_of(i)], 0, 2.54, p.kind));
        }
    }
    for (i, n) in right.iter().enumerate() {
        if let Some(n) = n {
            let p = by(n);
            out.push(sp(&p.pad, &p.name, [x1 + 2.54, y_of(i)], 180, 2.54, p.kind));
        }
    }
    let xs = |k: usize| -((k as f64 - 1.0) * 2.54) / 2.0;
    for (i, n) in top.iter().enumerate() {
        let p = by(n);
        let x = crate::geom::snap(xs(top.len()) + i as f64 * 2.54, 1.27);
        out.push(sp(&p.pad, &p.name, [x, ytop + 2.54], 270, 2.54, p.kind));
    }
    for (i, n) in bottom.iter().enumerate() {
        let p = by(n);
        let x = crate::geom::snap(xs(bottom.len()) + i as f64 * 2.54, 1.27);
        out.push(sp(&p.pad, &p.name, [x, ybot - 2.54], 90, 2.54, p.kind));
    }
    // Only one symbol pin per pad.
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|p| seen.insert(p.pad.clone()));
    let body = vec![Prim::Rect {
        a: [x0, ybot],
        b: [x1, ytop],
        w: 0.254,
        fill: true,
    }];
    finish(kicad, body, out, true, true)
}

/// Connector: all pins on the left.
pub(crate) fn sym_conn(kicad: &str, pins: &[PinDef]) -> SymbolDef {
    let nums: Vec<String> = pins.iter().map(|p| p.num.clone()).collect();
    let left: Vec<Option<&str>> = nums.iter().map(|n| Some(n.as_str())).collect();
    let mut s = sym_box(kicad, pins, &left, &[], &[], &[]);
    s.show_pin_numbers = true;
    s
}

/// The pinout explorer fixture: boards also in src/lib/pinouts.ts, in its
/// convention (USB at the top, left then right header, from the USB end).
pub fn pinout_fixture() -> String {
    let lib = library();
    let names = |id: &str, nums: Vec<usize>| -> Vec<String> {
        nums.into_iter()
            .map(|n| {
                lib.get(id)
                    .unwrap()
                    .pin(&n.to_string())
                    .unwrap()
                    .name
                    .clone()
            })
            .collect()
    };
    let v = serde_json::json!({
        "arduino-nano": { "left": names("arduino-nano", (16..=30).collect()), "right": names("arduino-nano", (1..=15).rev().collect()) },
        "rpi-pico": { "left": names("rpi-pico", (1..=20).collect()), "right": names("rpi-pico", (21..=40).rev().collect()) },
    });
    serde_json::to_string_pretty(&v).unwrap() + "\n"
}
