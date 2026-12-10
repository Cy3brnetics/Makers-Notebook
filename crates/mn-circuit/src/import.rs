//! Import a KiCad netlist (`.net`, "E" format) into a circuit: components are
//! matched to library parts by footprint, symbol, then value; nets become
//! logical connections, ready for the auto breadboard.

use crate::library::library;
use crate::model::{Circuit, Link, Part, PinRef};
use crate::{OpError, Origin};
use mn_kicad::sexpr::{parse, Node};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ImportedComponent {
    pub reference: String,
    pub value: String,
    pub footprint: String,
    pub lib: String,
    pub part: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ImportedNet {
    pub name: String,
    /// "REF.PAD", sorted.
    pub nodes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ImportedNetlist {
    pub components: Vec<ImportedComponent>,
    pub nets: Vec<ImportedNet>,
}

fn field(n: &Node, name: &str) -> String {
    n.find(name)
        .and_then(|x| x.str_at(1))
        .unwrap_or("")
        .to_string()
}

pub fn kicad_netlist(text: &str) -> Result<ImportedNetlist, String> {
    let root = parse(text).map_err(|e| e.to_string())?;
    if root.head() != Some("export") {
        return Err("not a KiCad netlist (expected (export ...))".into());
    }
    let mut components = Vec::new();
    if let Some(cs) = root.find("components") {
        for c in cs.find_all("comp") {
            let ls = c.find("libsource");
            components.push(ImportedComponent {
                reference: field(c, "ref"),
                value: field(c, "value"),
                footprint: field(c, "footprint"),
                lib: ls.map(|l| field(l, "lib")).unwrap_or_default(),
                part: ls.map(|l| field(l, "part")).unwrap_or_default(),
            });
        }
    }
    let mut nets = Vec::new();
    if let Some(ns) = root.find("nets") {
        for n in ns.find_all("net") {
            let nodes: BTreeSet<String> = n
                .find_all("node")
                .map(|x| format!("{}.{}", field(x, "ref"), field(x, "pin")))
                .collect();
            nets.push(ImportedNet {
                name: field(n, "name"),
                nodes: nodes.into_iter().collect(),
            });
        }
    }
    Ok(ImportedNetlist { components, nets })
}

/// Best library part for an imported component.
pub fn match_part(c: &ImportedComponent) -> Option<&'static str> {
    let lib = library();
    let sym = format!("{}:{}", c.lib, c.part);
    let by_fp: Vec<_> = lib
        .all()
        .filter(|p| !c.footprint.is_empty() && p.footprint.kicad == c.footprint)
        .collect();
    if by_fp.len() == 1 {
        return Some(by_fp[0].id.as_str());
    }
    if let Some(p) = by_fp.iter().find(|p| p.symbol.kicad == sym) {
        return Some(p.id.as_str());
    }
    if let Some(p) = lib.all().find(|p| p.symbol.kicad == sym && !p.hidden) {
        return Some(p.id.as_str());
    }
    let v = c.value.to_lowercase();
    lib.search(&v).first().map(|p| p.id.as_str()).or_else(|| {
        let prefix: String = c
            .reference
            .chars()
            .take_while(|ch| ch.is_ascii_alphabetic())
            .collect();
        match prefix.as_str() {
            "R" => Some("resistor"),
            "C" => Some("capacitor-ceramic"),
            "D" => Some("diode"),
            "LED" => Some("led-5mm"),
            "Q" => Some("npn-to92"),
            _ => None,
        }
    })
}

/// A circuit from an imported netlist (parts not yet placed anywhere).
pub fn to_circuit(name: &str, net: &ImportedNetlist, actor: &Origin) -> Result<Circuit, OpError> {
    let mut c = Circuit::new(name);
    let mut missing = Vec::new();
    for comp in &net.components {
        match match_part(comp) {
            Some(id) => {
                let def = library().get(id).unwrap();
                let value = crate::units::normalise(def.value_kind, &comp.value)
                    .unwrap_or_else(|_| def.default_value.clone());
                c.parts.push(Part {
                    reference: comp.reference.clone(),
                    part: id.into(),
                    value,
                    origin: actor.clone(),
                    edited: None,
                    bb: None,
                    sch: None,
                    pcb: None,
                    props: Default::default(),
                });
            }
            None => missing.push(format!(
                "{} ({}, {})",
                comp.reference, comp.value, comp.footprint
            )),
        }
    }
    if !missing.is_empty() {
        return Err(OpError::msg(format!(
            "no library part for {}",
            missing.join(", ")
        )));
    }
    for n in &net.nets {
        let pins: Vec<PinRef> = n
            .nodes
            .iter()
            .filter_map(|node| {
                let (r, pad) = node.split_once('.')?;
                let p = c.part(r)?;
                let pin = p.def().pins.iter().find(|x| x.pad == pad)?;
                Some(PinRef::new(r, &pin.num))
            })
            .collect();
        for w in pins.windows(2) {
            c.links.push(Link {
                a: w[0].clone(),
                b: w[1].clone(),
                origin: actor.clone(),
            });
        }
    }
    crate::schematic::autoplace(&mut c, true, actor);
    c.normalize();
    Ok(c)
}
