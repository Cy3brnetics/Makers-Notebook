//! The shared netlist, derived (never stored) from every view: breadboard
//! tie points and jumpers, schematic wires and labels, and logical links.
//! Each view's own connectivity is kept too, so a connection present in one
//! view but not drawn in another is reported as unrouted there.

use crate::geom::{dist, P};
use crate::library::{library, PinType};
use crate::model::{natural_cmp, Circuit, End, PinRef};
use crate::View;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Net {
    pub name: String,
    pub pins: Vec<PinRef>,
    /// A supply or ground net (wide traces, power symbols).
    pub power: bool,
    /// Supply voltage when known.
    pub voltage: Option<f64>,
}

impl Net {
    /// Distinct part references on the net.
    pub fn parts(&self) -> Vec<String> {
        let s: BTreeSet<String> = self.pins.iter().map(|p| p.part.clone()).collect();
        let mut v: Vec<String> = s.into_iter().collect();
        v.sort_by(|a, b| natural_cmp(a, b));
        v
    }
    pub fn is_ground(&self) -> bool {
        self.voltage == Some(0.0)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Short {
    /// Power nets joined (e.g. ["3V3", "GND"]); empty for a part shorted on itself.
    pub nets: Vec<String>,
    /// The part whose own pins share a breadboard strip.
    pub part: Option<String>,
    pub pins: Vec<PinRef>,
    pub message: String,
}

/// A connection that is in the shared netlist but not drawn in a view.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Ratsnest {
    pub net: String,
    pub a: PinRef,
    pub b: PinRef,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Netlist {
    /// Nets joining two or more parts (or named by a label), sorted by name.
    pub nets: Vec<Net>,
    pub shorts: Vec<Short>,
    /// Pins on no net.
    pub unconnected: Vec<PinRef>,
    pub unrouted_breadboard: Vec<Ratsnest>,
    pub unrouted_schematic: Vec<Ratsnest>,
    #[serde(skip)]
    by_pin: HashMap<PinRef, usize>,
    #[serde(skip)]
    part_ids: HashMap<String, String>,
}

impl Netlist {
    /// The net of a pin given as "U1.34", "U1.GPIO2" or "U1.GND".
    pub fn net_of(&self, pin: &str) -> Option<&Net> {
        let p = PinRef::parse(pin)?;
        self.net_of_pin(&self.resolve(&p)?)
    }
    pub fn net_of_pin(&self, p: &PinRef) -> Option<&Net> {
        self.by_pin.get(p).map(|i| &self.nets[*i])
    }
    pub fn net_named(&self, name: &str) -> Option<&Net> {
        self.nets.iter().find(|n| n.name == name)
    }
    fn resolve(&self, p: &PinRef) -> Option<PinRef> {
        let def = library().get(self.part_ids.get(&p.part)?)?;
        Some(PinRef::new(&p.part, &def.find_pin(&p.pin)?.num))
    }
    pub fn unrouted(&self, v: View) -> Vec<Ratsnest> {
        match v {
            View::Breadboard => self.unrouted_breadboard.clone(),
            View::Schematic => self.unrouted_schematic.clone(),
            View::Pcb => vec![],
        }
    }
}

struct Uf(Vec<usize>);
impl Uf {
    fn new(n: usize) -> Uf {
        Uf((0..n).collect())
    }
    fn find(&mut self, mut a: usize) -> usize {
        while self.0[a] != a {
            self.0[a] = self.0[self.0[a]];
            a = self.0[a];
        }
        a
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.0[ra.max(rb)] = ra.min(rb);
        }
    }
}

/// Voltage implied by a power net name: "3V3" 3.3, "5V" 5, "GND" 0, "12V" 12.
pub fn voltage_of_name(name: &str) -> Option<f64> {
    let n = name.trim_start_matches('+').to_ascii_uppercase();
    if matches!(
        n.as_str(),
        "GND" | "AGND" | "DGND" | "VSS" | "0V" | "GROUND"
    ) || n.starts_with("GND")
    {
        return Some(0.0);
    }
    if let Some((a, b)) = n.split_once('V') {
        if let (Ok(x), true) = (a.parse::<f64>(), b.chars().all(|c| c.is_ascii_digit())) {
            let frac: f64 = if b.is_empty() {
                0.0
            } else {
                format!("0.{b}").parse().unwrap_or(0.0)
            };
            return Some(x + frac);
        }
    }
    None
}

/// Names that are power nets whatever is on them.
pub fn is_power_name(name: &str) -> bool {
    let n = name.trim_start_matches('+').to_ascii_uppercase();
    voltage_of_name(name).is_some()
        || [
            "VCC", "VDD", "VBAT", "VBUS", "VIN", "VSYS", "VM", "VMOT", "VOUT", "IOREF",
        ]
        .contains(&n.as_str())
}

pub fn derive(c: &Circuit) -> Netlist {
    // ---- nodes: every pin, then breadboard tie-point groups
    let mut pins: Vec<PinRef> = Vec::new();
    let mut idx: HashMap<PinRef, usize> = HashMap::new();
    for p in &c.parts {
        for pin in &p.def().pins {
            let r = PinRef::new(&p.reference, &pin.num);
            idx.insert(r.clone(), pins.len());
            pins.push(r);
        }
    }
    let npins = pins.len();
    let mut groups: BTreeMap<String, usize> = BTreeMap::new();
    let group_node = |key: String, groups: &mut BTreeMap<String, usize>| -> usize {
        let n = npins + groups.len();
        *groups.entry(key).or_insert(n)
    };
    let mut internal: Vec<(usize, usize)> = Vec::new();
    let mut bb: Vec<(usize, usize)> = Vec::new();
    let mut sch: Vec<(usize, usize)> = Vec::new();
    let mut links: Vec<(usize, usize)> = Vec::new();
    for p in &c.parts {
        let def = p.def();
        let mut first: HashMap<String, usize> = HashMap::new();
        for pin in &def.pins {
            let i = idx[&PinRef::new(&p.reference, &pin.num)];
            match first.get(&def.internal_key(pin)) {
                Some(j) => internal.push((*j, i)),
                None => {
                    first.insert(def.internal_key(pin), i);
                }
            }
        }
    }
    // Breadboard: legs in holes, and wires.
    let mut strip_pins: BTreeMap<String, Vec<PinRef>> = BTreeMap::new();
    for p in &c.parts {
        for (num, w) in c.bb_pins(p) {
            if let Some((board, hole)) = c.hole_at(w) {
                let b = c.board(&board).unwrap();
                let g = format!("{board}/{}", b.layout().group_of(&hole).unwrap());
                let n = group_node(g.clone(), &mut groups);
                let r = PinRef::new(&p.reference, &num);
                bb.push((idx[&r], n));
                strip_pins.entry(g).or_default().push(r);
            }
        }
    }
    for w in &c.breadboard.wires {
        let mut end = |e: &End| -> Option<usize> {
            match e {
                End::Pin(r) => idx.get(r).copied(),
                End::Hole { board, hole } => {
                    let b = c.board(board)?;
                    let g = b.layout().group_of(hole)?;
                    Some(group_node(format!("{board}/{g}"), &mut groups))
                }
            }
        };
        if let (Some(a), Some(b)) = (end(&w.a), end(&w.b)) {
            bb.push((a, b));
        }
    }
    // Schematic: wires and same-name labels.
    for w in &c.schematic.wires {
        if let (Some(a), Some(b)) = (idx.get(&w.a), idx.get(&w.b)) {
            sch.push((*a, *b));
        }
    }
    let mut label_first: HashMap<String, usize> = HashMap::new();
    let mut labels_on: HashMap<usize, Vec<(String, bool)>> = HashMap::new();
    for l in &c.schematic.labels {
        let Some(i) = idx.get(&l.pin).copied() else {
            continue;
        };
        labels_on
            .entry(i)
            .or_default()
            .push((l.net.clone(), l.power));
        match label_first.get(&l.net) {
            Some(j) => sch.push((*j, i)),
            None => {
                label_first.insert(l.net.clone(), i);
            }
        }
    }
    for l in &c.links {
        if let (Some(a), Some(b)) = (idx.get(&l.a), idx.get(&l.b)) {
            links.push((*a, *b));
        }
    }
    let total = npins + groups.len();
    let build = |sets: &[&Vec<(usize, usize)>]| {
        let mut u = Uf::new(total);
        for s in sets {
            for (a, b) in s.iter() {
                u.union(*a, *b);
            }
        }
        u
    };
    let mut all = build(&[&internal, &bb, &sch, &links]);
    let mut ubb = build(&[&internal, &bb]);
    let mut usch = build(&[&internal, &sch]);

    // ---- components of the shared netlist
    let mut comps: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..npins {
        comps.entry(all.find(i)).or_default().push(i);
    }
    let def_pin = |r: &PinRef| c.part(&r.part).and_then(|p| p.def().pin(&r.pin));
    let mut out = Netlist {
        part_ids: c
            .parts
            .iter()
            .map(|p| (p.reference.clone(), p.part.clone()))
            .collect(),
        ..Default::default()
    };
    let mut used_names: BTreeSet<String> = BTreeSet::new();
    let mut members: Vec<Vec<usize>> = comps.into_values().collect();
    members.sort_by(|a, b| pins[a[0]].cmp(&pins[b[0]]));
    let mut nets = Vec::new();
    for m in members {
        let mut refs: Vec<PinRef> = m.iter().map(|i| pins[*i].clone()).collect();
        refs.sort();
        let labels: BTreeSet<String> = m
            .iter()
            .flat_map(|i| labels_on.get(i).cloned().unwrap_or_default())
            .map(|(n, _)| n)
            .collect();
        let nparts = refs
            .iter()
            .map(|r| r.part.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        // Power identities on the net: (name, voltage).
        let mut ids: BTreeSet<(String, i64)> = BTreeSet::new();
        let mut hint_out: BTreeSet<String> = BTreeSet::new();
        let mut hint_in: BTreeSet<String> = BTreeSet::new();
        let mut volt: Option<f64> = None;
        for r in &refs {
            if let Some(d) = def_pin(r) {
                if let Some(h) = &d.net_hint {
                    if d.kind == PinType::PowerOut {
                        hint_out.insert(h.clone());
                        if let Some(v) = d.v_out {
                            ids.insert((h.clone(), (v * 10.0).round() as i64));
                            volt = Some(volt.map_or(v, |x: f64| x.max(v)));
                        }
                    } else {
                        hint_in.insert(h.clone());
                    }
                }
            }
        }
        for (n, power) in m
            .iter()
            .flat_map(|i| labels_on.get(i).cloned().unwrap_or_default())
        {
            if let (true, Some(v)) = (power || is_power_name(&n), voltage_of_name(&n)) {
                ids.insert((n.clone(), (v * 10.0).round() as i64));
                volt.get_or_insert(v);
            }
        }
        let volts: BTreeSet<i64> = ids.iter().map(|x| x.1).collect();
        // A lone part (or one part's internal group) is no net, unless it shorts two supplies.
        if nparts < 2 && labels.is_empty() && volts.len() < 2 {
            out.unconnected.extend(refs);
            continue;
        }
        let name = if let Some(l) = labels.iter().next() {
            l.clone()
        } else if let Some(h) = hint_out
            .iter()
            .find(|h| volts.len() <= 1 || *h != "GND")
            .or(hint_out.iter().next())
        {
            h.clone()
        } else if let Some(h) = hint_in.iter().next() {
            h.clone()
        } else {
            let r = &refs[0];
            format!(
                "Net-({}-Pad{})",
                r.part,
                c.pad_of(r).unwrap_or_else(|| r.pin.clone())
            )
        };
        if volts.len() > 1 {
            let names: BTreeSet<String> = ids.iter().map(|x| x.0.clone()).collect();
            let names: Vec<String> = names.into_iter().collect();
            let culprits: Vec<PinRef> = refs
                .iter()
                .filter(|r| {
                    def_pin(r)
                        .map(|d| d.kind == PinType::PowerOut && d.net_hint.is_some())
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            out.shorts.push(Short {
                message: format!(
                    "short between {}: {}",
                    names.join(" and "),
                    culprits
                        .iter()
                        .map(|p| p.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                nets: names,
                part: None,
                pins: culprits,
            });
        }
        let mut unique = name.clone();
        let mut k = 2;
        while used_names.contains(&unique) {
            unique = format!("{name}_{k}");
            k += 1;
        }
        used_names.insert(unique.clone());
        let power = is_power_name(&unique)
            || !hint_out.is_empty()
            || hint_in.iter().any(|h| is_power_name(h))
            || c.pcb.rules.power_nets.contains(&unique);
        let voltage = volt.or_else(|| voltage_of_name(&unique));
        nets.push((
            Net {
                name: unique,
                pins: refs,
                power,
                voltage,
            },
            m,
        ));
    }
    nets.sort_by(|a, b| natural_cmp(&a.0.name, &b.0.name));
    // Same-part shorts on one strip.
    for (g, rs) in &strip_pins {
        let mut seen: BTreeMap<(String, String), PinRef> = BTreeMap::new();
        for r in rs {
            let p = c.part(&r.part).unwrap();
            let key = p.def().internal_key(p.def().pin(&r.pin).unwrap());
            seen.entry((r.part.clone(), key))
                .or_insert_with(|| r.clone());
        }
        let mut per_part: BTreeMap<String, Vec<PinRef>> = BTreeMap::new();
        for ((part, _), r) in seen {
            per_part.entry(part).or_default().push(r);
        }
        for (part, mut rs) in per_part {
            if rs.len() > 1 {
                rs.sort();
                let (board, grp) = g.split_once('/').unwrap();
                let strip = c
                    .board(board)
                    .map(|b| b.layout())
                    .map(|l| {
                        l.group_holes(grp)
                            .first()
                            .map(|h| l.describe(h))
                            .unwrap_or_default()
                    })
                    .unwrap_or_default();
                out.shorts.push(Short {
                    nets: vec![],
                    part: Some(part.clone()),
                    message: format!(
                        "{part}: pins {} are in the same breadboard strip ({strip})",
                        rs.iter()
                            .map(|r| r.pin.clone())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    pins: rs,
                });
            }
        }
    }
    // Index and unrouted per view.
    for (i, (n, _)) in nets.iter().enumerate() {
        for p in &n.pins {
            out.by_pin.insert(p.clone(), i);
        }
    }
    let bb_pos: HashMap<PinRef, P> = c
        .parts
        .iter()
        .flat_map(|p| {
            c.bb_pins(p)
                .into_iter()
                .map(move |(n, w)| (PinRef::new(&p.reference, &n), w))
        })
        .collect();
    let sch_pos: HashMap<PinRef, P> = c
        .parts
        .iter()
        .flat_map(|p| {
            c.sch_pins(p)
                .into_iter()
                .map(move |(n, w, _)| (PinRef::new(&p.reference, &n), w))
        })
        .collect();
    for (n, m) in &nets {
        out.unrouted_breadboard
            .extend(ratsnest(&n.name, m, &pins, &mut ubb, &bb_pos));
        out.unrouted_schematic
            .extend(ratsnest(&n.name, m, &pins, &mut usch, &sch_pos));
    }
    out.nets = nets.into_iter().map(|(n, _)| n).collect();
    out.unconnected.sort();
    out
}

/// Minimum spanning tree between a net's islands in one view.
fn ratsnest(
    net: &str,
    members: &[usize],
    pins: &[PinRef],
    u: &mut Uf,
    pos: &HashMap<PinRef, P>,
) -> Vec<Ratsnest> {
    let mut islands: BTreeMap<usize, Vec<&PinRef>> = BTreeMap::new();
    for i in members {
        islands.entry(u.find(*i)).or_default().push(&pins[*i]);
    }
    let isl: Vec<Vec<&PinRef>> = islands.into_values().collect();
    if isl.len() < 2 {
        return vec![];
    }
    let d = |a: &PinRef, b: &PinRef| match (pos.get(a), pos.get(b)) {
        (Some(x), Some(y)) => dist(*x, *y),
        _ => 1e6,
    };
    let mut done = vec![false; isl.len()];
    done[0] = true;
    let mut out = Vec::new();
    for _ in 1..isl.len() {
        let mut best: Option<(f64, usize, &PinRef, &PinRef)> = None;
        for (i, a) in isl.iter().enumerate().filter(|(i, _)| done[*i]) {
            let _ = i;
            for (j, b) in isl.iter().enumerate().filter(|(j, _)| !done[*j]) {
                for x in a {
                    for y in b {
                        let dd = d(x, y);
                        if best.map(|b| dd < b.0).unwrap_or(true) {
                            best = Some((dd, j, x, y));
                        }
                    }
                }
            }
        }
        let (_, j, x, y) = best.unwrap();
        done[j] = true;
        out.push(Ratsnest {
            net: net.into(),
            a: x.clone(),
            b: y.clone(),
        });
    }
    out
}
