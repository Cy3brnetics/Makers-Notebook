//! Electrical rule checks (hard-coded): shorts, unconnected required pins,
//! undriven power, outputs tied together, voltage domains, I2C pull-ups, LED
//! series resistors, decoupling capacitors, regulator current budgets and
//! ESP32 flash pins.

use crate::library::{Category, PinDef, PinType};
use crate::model::{Circuit, PinRef};
use crate::netlist::{Net, Netlist};
use crate::{Issue, Severity};
use std::collections::{BTreeMap, BTreeSet};

fn pin_def<'a>(c: &'a Circuit, r: &PinRef) -> Option<&'a PinDef> {
    c.part(&r.part)?.def().pin(&r.pin)
}

fn label(c: &Circuit, r: &PinRef) -> String {
    match pin_def(c, r) {
        Some(d) if d.name != d.num => format!("{}.{}", r.part, d.name),
        _ => r.to_string(),
    }
}

fn is_resistor(c: &Circuit, part: &str) -> bool {
    c.part(part)
        .map(|p| matches!(p.part.as_str(), "resistor" | "potentiometer"))
        .unwrap_or(false)
}

fn is_cap(c: &Circuit, part: &str) -> bool {
    c.part(part)
        .map(|p| p.part.starts_with("capacitor"))
        .unwrap_or(false)
}

/// The other pin's net of a two-pin part.
fn other_net<'a>(c: &Circuit, n: &'a Netlist, r: &PinRef) -> Option<&'a Net> {
    let p = c.part(&r.part)?;
    let mine = pin_def(c, r)?.pad.clone();
    let other = p
        .def()
        .pins
        .iter()
        .find(|x| x.num != r.pin && x.pad != mine)?;
    n.net_of_pin(&PinRef::new(&r.part, &other.num))
}

pub fn check(c: &Circuit) -> Vec<Issue> {
    let n = c.netlist();
    check_with(c, &n)
}

pub fn check_with(c: &Circuit, n: &Netlist) -> Vec<Issue> {
    let mut out = Vec::new();
    for s in &n.shorts {
        out.push(
            Issue::new("short", Severity::Error, s.message.clone())
                .at(s.pins.iter().map(|p| p.to_string()).chain(s.part.clone()))
                .nets(s.nets.clone()),
        );
    }
    let connected: BTreeSet<&PinRef> = n.nets.iter().flat_map(|x| x.pins.iter()).collect();

    // Unconnected required pins (only for parts that are wired at all).
    for p in &c.parts {
        let def = p.def();
        let any = def
            .pins
            .iter()
            .any(|x| connected.contains(&PinRef::new(&p.reference, &x.num)));
        if !any {
            if !c.parts.is_empty() && c.parts.len() > 1 {
                out.push(
                    Issue::new(
                        "part_unconnected",
                        Severity::Info,
                        format!(
                            "{} ({}) is not connected to anything",
                            p.reference, def.name
                        ),
                    )
                    .at([p.reference.clone()]),
                );
            }
            continue;
        }
        let mut groups: BTreeMap<String, (bool, Vec<&PinDef>)> = BTreeMap::new();
        for pin in &def.pins {
            let req = pin.required && !(def.self_powered && matches!(pin.kind, PinType::PowerIn));
            if !req && pin.group.is_none() {
                continue;
            }
            let e = groups
                .entry(def.internal_key(pin))
                .or_insert((false, vec![]));
            e.0 |= connected.contains(&PinRef::new(&p.reference, &pin.num));
            if req {
                e.1.push(pin);
            }
        }
        for (_, (ok, req)) in groups {
            if let (false, Some(pin)) = (ok, req.first()) {
                out.push(
                    Issue::new(
                        "unconnected_pin",
                        Severity::Warning,
                        format!(
                            "{}.{} ({}) is not connected",
                            p.reference, pin.name, def.name
                        ),
                    )
                    .at([format!("{}.{}", p.reference, pin.num)]),
                );
            }
        }
    }

    for net in &n.nets {
        let defs: Vec<(&PinRef, &PinDef)> = net
            .pins
            .iter()
            .filter_map(|r| pin_def(c, r).map(|d| (r, d)))
            .collect();
        let has = |k: PinType| defs.iter().any(|(_, d)| d.kind == k);
        // Undriven power.
        let external = net.pins.iter().any(|r| {
            c.part(&r.part)
                .map(|p| p.def().category == Category::Connector)
                .unwrap_or(false)
        });
        if has(PinType::PowerIn) && !has(PinType::PowerOut) && !external {
            let who: Vec<String> = defs
                .iter()
                .filter(|(_, d)| d.kind == PinType::PowerIn)
                .map(|(r, _)| label(c, r))
                .collect();
            out.push(Issue::new("power_not_driven", Severity::Warning, format!("net {}: power input {} has no supply (connect a regulator, battery, board supply pin or a power connector)", net.name, who.join(", "))).at(who.clone()).nets([net.name.clone()]));
        }
        // Outputs tied.
        let outs: Vec<String> = defs
            .iter()
            .filter(|(_, d)| d.kind == PinType::Output && d.v_out.is_some())
            .map(|(r, _)| label(c, r))
            .collect();
        if outs.len() > 1 {
            out.push(
                Issue::new(
                    "outputs_tied",
                    Severity::Error,
                    format!(
                        "net {}: outputs {} drive each other",
                        net.name,
                        outs.join(" and ")
                    ),
                )
                .at(outs)
                .nets([net.name.clone()]),
            );
        }
        let sups: BTreeMap<String, Vec<String>> = defs
            .iter()
            .filter(|(_, d)| d.kind == PinType::PowerOut && d.v_out.unwrap_or(0.0) > 0.0)
            .fold(BTreeMap::new(), |mut m, (r, _)| {
                m.entry(r.part.clone())
                    .or_insert_with(Vec::new)
                    .push(label(c, r));
                m
            });
        if sups.len() > 1
            && n.shorts
                .iter()
                .all(|s| s.part.is_some() || !s.nets.contains(&net.name))
        {
            let who: Vec<String> = sups.values().map(|v| v[0].clone()).collect();
            out.push(
                Issue::new(
                    "two_supplies",
                    Severity::Warning,
                    format!(
                        "net {}: two supplies ({}) drive it; one may back-feed the other",
                        net.name,
                        who.join(", ")
                    ),
                )
                .at(who)
                .nets([net.name.clone()]),
            );
        }
        // Voltage domains.
        let driver = defs
            .iter()
            .filter(|(_, d)| {
                matches!(
                    d.kind,
                    PinType::Output | PinType::Bidirectional | PinType::PowerOut
                ) && d.v_out.is_some()
            })
            .max_by(|a, b| a.1.v_out.partial_cmp(&b.1.v_out).unwrap());
        if let Some((dr, dd)) = driver {
            let v = dd.v_out.unwrap();
            for (r, d) in &defs {
                if r == dr {
                    continue;
                }
                if let Some(m) = d.v_max {
                    if m + 0.05 < v {
                        out.push(Issue::new("voltage_domain", Severity::Error, format!("{} tolerates at most {m} V but {} drives net {} to {v} V; add a level shifter or a divider", label(c, r), label(c, dr), net.name)).at([r.to_string(), dr.to_string()]).nets([net.name.clone()]));
                    }
                }
            }
        }
        // Pull-ups to a higher rail through a resistor.
        let vmin = defs
            .iter()
            .filter_map(|(_, d)| d.v_max)
            .fold(f64::INFINITY, f64::min);
        if vmin.is_finite() && !net.power {
            for r in net.pins.iter().filter(|r| is_resistor(c, &r.part)) {
                if let Some(o) = other_net(c, n, r) {
                    if let Some(v) = o.voltage.filter(|v| *v > vmin + 0.05) {
                        out.push(Issue::new("pullup_overvoltage", Severity::Warning, format!("{} pulls net {} up to {} ({v} V) but a pin on it tolerates only {vmin} V", r.part, net.name, o.name)).at([r.part.clone()]).nets([net.name.clone(), o.name.clone()]));
                    }
                }
            }
        }
        // I2C pull-ups.
        let i2c = defs
            .iter()
            .any(|(_, d)| d.func.iter().any(|f| f == "i2c_sda" || f == "i2c_scl"));
        if i2c && net.parts().len() > 1 {
            let onboard = net
                .parts()
                .iter()
                .any(|p| c.part(p).map(|x| x.def().i2c_pullups).unwrap_or(false));
            let resistor = net
                .pins
                .iter()
                .filter(|r| is_resistor(c, &r.part))
                .any(|r| {
                    other_net(c, n, r)
                        .map(|o| o.power && !o.is_ground())
                        .unwrap_or(false)
                });
            if !onboard && !resistor {
                out.push(
                    Issue::new(
                        "i2c_no_pullup",
                        Severity::Warning,
                        format!(
                            "I2C net {} has no pull-up resistor (add 4.7 kΩ to 3.3 V)",
                            net.name
                        ),
                    )
                    .nets([net.name.clone()]),
                );
            }
        }
        // Flash pins.
        for (r, d) in &defs {
            if d.func.iter().any(|f| f == "flash") {
                out.push(
                    Issue::new(
                        "flash_pin",
                        Severity::Warning,
                        format!(
                            "{} is wired to the module's SPI flash; using it will crash the ESP32",
                            label(c, r)
                        ),
                    )
                    .at([r.to_string()])
                    .nets([net.name.clone()]),
                );
            }
        }
    }

    // LEDs need a series resistor.
    for p in c.parts.iter().filter(|p| p.part.starts_with("led-")) {
        let nets: Vec<&Net> = p
            .def()
            .pins
            .iter()
            .filter_map(|x| n.net_of_pin(&PinRef::new(&p.reference, &x.num)))
            .collect();
        if nets.is_empty() {
            continue;
        }
        let limited = nets.iter().any(|net| {
            net.pins
                .iter()
                .any(|r| r.part != p.reference && is_resistor(c, &r.part))
        });
        if !limited {
            out.push(
                Issue::new(
                    "led_no_resistor",
                    Severity::Warning,
                    format!(
                        "LED {} has no series resistor: it (or the pin driving it) will burn out",
                        p.reference
                    ),
                )
                .at([p.reference.clone()])
                .nets(nets.iter().map(|x| x.name.clone())),
            );
        } else if let Some(cur) = led_current(c, n, &p.reference) {
            if cur > 25.0 {
                out.push(
                    Issue::new(
                        "led_current",
                        Severity::Warning,
                        format!(
                            "LED {} runs at about {cur:.0} mA; use a larger resistor",
                            p.reference
                        ),
                    )
                    .at([p.reference.clone()]),
                );
            }
        }
    }

    // Decoupling capacitors.
    for p in c.parts.iter().filter(|p| p.def().needs_decoupling) {
        for pin in p.def().pins.iter().filter(|x| {
            matches!(x.kind, PinType::PowerIn | PinType::PowerOut)
                && x.net_hint.as_deref() != Some("GND")
        }) {
            let Some(net) = n.net_of_pin(&PinRef::new(&p.reference, &pin.num)) else {
                continue;
            };
            let ok = net
                .pins
                .iter()
                .filter(|r| is_cap(c, &r.part))
                .any(|r| other_net(c, n, r).map(|o| o.is_ground()).unwrap_or(false));
            if !ok {
                out.push(Issue::new("decoupling_missing", Severity::Warning, format!("{}.{} has no capacitor to ground on net {} (add 100 nF close to the pin{})", p.reference, pin.name, net.name, if p.part == "ams1117-3v3" && pin.name == "VO" { "; the AMS1117 needs ≥10 µF on its output" } else { "" })).at([format!("{}.{}", p.reference, pin.num)]).nets([net.name.clone()]));
            }
        }
    }

    // Current budget of supplies.
    for net in n.nets.iter().filter(|x| x.power && !x.is_ground()) {
        let supplies: Vec<(&PinRef, f64)> = net
            .pins
            .iter()
            .filter_map(|r| {
                pin_def(c, r)
                    .filter(|d| d.kind == PinType::PowerOut)
                    .and_then(|d| d.i_max_ma)
                    .map(|m| (r, m))
            })
            .collect();
        let Some((sup, budget)) = supplies
            .iter()
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
            .copied()
        else {
            continue;
        };
        let mut load = 0.0;
        let mut who = Vec::new();
        for part in net.parts() {
            if part == sup.part {
                continue;
            }
            let p = c.part(&part).unwrap();
            let powered = p.def().pins.iter().any(|x| {
                x.kind == PinType::PowerIn && net.pins.contains(&PinRef::new(&part, &x.num))
            });
            if powered && p.def().est_ma > 0.0 {
                load += p.def().est_ma;
                who.push(format!("{part} ~{:.0} mA", p.def().est_ma));
            }
        }
        if load > budget {
            out.push(Issue::new("current_budget", Severity::Warning, format!("net {}: loads draw about {load:.0} mA ({}) but {} supplies at most {budget:.0} mA", net.name, who.join(", "), label(c, sup))).at([sup.to_string()]).nets([net.name.clone()]));
        }
    }
    out.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(a.code.cmp(&b.code))
            .then(a.message.cmp(&b.message))
    });
    out
}

/// Estimated LED current from the supply on the far side of its resistor.
fn led_current(c: &Circuit, n: &Netlist, led: &str) -> Option<f64> {
    let p = c.part(led)?;
    let vf = match p.value.to_lowercase().as_str() {
        v if v.contains("blue") || v.contains("white") || v.contains("green") => 3.0,
        _ => 2.0,
    };
    let anode = n.net_of_pin(&PinRef::new(led, "2"))?;
    let cathode = n.net_of_pin(&PinRef::new(led, "1"))?;
    for (net, other) in [(anode, cathode), (cathode, anode)] {
        // The series resistor on this side, if any (the first one found).
        if let Some(r) = net.pins.iter().find(|r| {
            c.part(&r.part)
                .map(|x| x.part == "resistor")
                .unwrap_or(false)
        }) {
            let far = other_net(c, n, r)?;
            let drive = far.voltage.or_else(|| {
                far.pins
                    .iter()
                    .filter_map(|q| pin_def(c, q))
                    .filter_map(|d| d.v_out)
                    .fold(None, |a: Option<f64>, v| Some(a.map_or(v, |x| x.max(v))))
            })?;
            let ohms = crate::units::parse_number(&c.part(&r.part)?.value)?;
            let v = if net.name == anode.name {
                drive - vf - other.voltage.unwrap_or(0.0)
            } else {
                other.voltage.unwrap_or(0.0) - vf - drive
            };
            return Some((v.abs() / ohms) * 1000.0);
        }
    }
    None
}
