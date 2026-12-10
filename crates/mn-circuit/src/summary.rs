//! `circuit_summary()`: compact text for a model's context.

use crate::model::Circuit;
use crate::Severity;

pub fn circuit_summary(c: &Circuit) -> String {
    let n = c.netlist();
    let mut s = format!(
        "Circuit \"{}\" (rev {}): {} parts, {} nets",
        c.name,
        c.rev,
        c.parts.len(),
        n.nets.len()
    );
    if !c.breadboard.boards.is_empty() {
        let b: Vec<String> = c
            .breadboard
            .boards
            .iter()
            .map(|b| format!("{} {:?}", b.id, b.kind).to_lowercase())
            .collect();
        s.push_str(&format!(", breadboards {}", b.join(", ")));
    }
    if let Some(b) = &c.pcb.board {
        s.push_str(&format!(
            ", PCB {}×{} mm with {} traces and {} vias",
            b.w,
            b.h,
            c.pcb.traces.len(),
            c.pcb.vias.len()
        ));
    }
    s.push_str(".\nParts:\n");
    for p in &c.parts {
        let def = p.def();
        let mut where_ = Vec::new();
        if let Some(b) = &p.bb {
            let pin1 = c
                .bb_pins(p)
                .first()
                .and_then(|x| c.hole_at(x.1))
                .map(|(b, h)| format!("{b}:{h}"))
                .unwrap_or_else(|| "off-board".into());
            where_.push(format!("breadboard pin1 {pin1} rot {}", b.rot));
        }
        if let Some(pl) = &p.pcb {
            where_.push(format!("pcb ({:.1},{:.1})", pl.x, pl.y));
        }
        s.push_str(&format!(
            "- {} {} \"{}\" by {}{}\n",
            p.reference,
            def.name,
            p.value,
            p.origin.label(),
            if where_.is_empty() {
                String::new()
            } else {
                format!("; {}", where_.join("; "))
            }
        ));
    }
    if !n.nets.is_empty() {
        s.push_str("Nets:\n");
        for net in &n.nets {
            let pins: Vec<String> = net
                .pins
                .iter()
                .map(|r| {
                    let name = c
                        .part(&r.part)
                        .and_then(|p| p.def().pin(&r.pin))
                        .map(|d| d.name.clone())
                        .unwrap_or_default();
                    if name.is_empty() || name == r.pin {
                        r.to_string()
                    } else {
                        format!("{}.{}", r.part, name)
                    }
                })
                .collect();
            let shown: Vec<String> = pins.iter().take(10).cloned().collect();
            s.push_str(&format!(
                "- {}: {}{}\n",
                net.name,
                shown.join(" "),
                if pins.len() > 10 {
                    format!(" +{}", pins.len() - 10)
                } else {
                    String::new()
                }
            ));
        }
    }
    let ub = n.unrouted_breadboard.len();
    let us = n.unrouted_schematic.len();
    if ub + us > 0 {
        s.push_str(&format!(
            "Unrouted: {ub} on the breadboard, {us} on the schematic.\n"
        ));
    }
    let erc: Vec<_> = c
        .erc()
        .into_iter()
        .filter(|i| i.severity >= Severity::Warning)
        .collect();
    if !erc.is_empty() {
        s.push_str("Checks:\n");
        for i in erc.iter().take(12) {
            s.push_str(&format!(
                "- [{}] {}: {}\n",
                i.code,
                if i.severity == Severity::Error {
                    "error"
                } else {
                    "warning"
                },
                i.message
            ));
        }
        if erc.len() > 12 {
            s.push_str(&format!("- …{} more\n", erc.len() - 12));
        }
    }
    let o = c.origin_summary().text;
    if !o.is_empty() {
        s.push_str(&format!("Made by: {o}.\n"));
    }
    if s.len() > 3800 {
        let mut cut = 3780;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n…(truncated)\n");
    }
    s
}
