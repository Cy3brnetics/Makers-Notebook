//! Drop-in alternative suggester (§3.15.2).
//!
//! Only claims what the data supports:
//! - passives: same category, unit, value (±0.5 %) and package; the candidate's
//!   tolerance is no worse, voltage and power ratings no lower, dielectric no worse;
//! - fasteners: same thread and length;
//! - anything else (ICs, modules): only parts the user put in the same
//!   `pin_group`. Pinouts are never inferred.

use crate::db::{Inventory, Part};
use crate::value;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Alternative {
    pub sku: String,
    pub name: String,
    pub available: f64,
    pub score: i32,
    pub reasons: Vec<String>,
    pub warnings: Vec<String>,
}

fn is_passive(p: &Part) -> bool {
    p.value.is_some() && p.unit.is_some()
}

/// Compare a candidate against the original. `None` = not a drop-in.
fn judge(orig: &Part, c: &Part) -> Option<(i32, Vec<String>, Vec<String>)> {
    let mut reasons = Vec::new();
    let mut warnings = Vec::new();
    let mut score = 0;
    if let (Some(g1), Some(g2)) = (&orig.pin_group, &c.pin_group) {
        if g1 == g2 {
            reasons.push(format!("same pin-compatible group '{g1}' (declared by you)"));
            score += 50;
        }
    }
    if is_passive(orig) {
        if !c.category.eq_ignore_ascii_case(&orig.category) || c.unit != orig.unit || !value::same_value(orig.value?, c.value?) {
            return None;
        }
        reasons.push(format!("same value {}", c.value_text.clone().unwrap_or_default()));
        match (&orig.package, &c.package) {
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => reasons.push(format!("same package {b}")),
            (None, _) => warnings.push("original package unknown".into()),
            _ => return None,
        }
        match (orig.tolerance_pct, c.tolerance_pct) {
            (Some(a), Some(b)) if b > a => return None,
            (Some(a), Some(b)) => {
                reasons.push(if b < a { format!("tighter tolerance ±{b}%") } else { format!("tolerance ±{b}%") });
                score += if b < a { 6 } else { 5 };
            }
            (Some(_), None) => warnings.push("candidate tolerance unknown".into()),
            _ => {}
        }
        for (name, unit, a, b) in [("voltage", "V", orig.voltage_v, c.voltage_v), ("power", "W", orig.power_w, c.power_w)] {
            match (a, b) {
                (Some(a), Some(b)) if b < a => return None,
                (Some(_), Some(b)) => {
                    reasons.push(format!("{name} rating {b} {unit}"));
                    score += 5;
                }
                (Some(_), None) => warnings.push(format!("candidate {name} rating unknown")),
                _ => {}
            }
        }
        match (orig.dielectric.as_deref().and_then(value::dielectric_rank), c.dielectric.as_deref().and_then(value::dielectric_rank)) {
            (Some(a), Some(b)) if b < a => return None,
            (Some(_), Some(_)) => {
                reasons.push(format!("dielectric {}", c.dielectric.clone().unwrap_or_default()));
                score += 5;
            }
            (Some(_), None) => warnings.push("candidate dielectric unknown".into()),
            _ => {}
        }
        score += 20;
    } else if orig.thread.is_some() {
        if c.thread != orig.thread || c.length_mm != orig.length_mm {
            return None;
        }
        reasons.push(format!("same thread {} x {} mm", c.thread.clone().unwrap_or_default(), c.length_mm.unwrap_or(0.0)));
        score += 20;
        if c.params.get("head") != orig.params.get("head") {
            warnings.push("different head style".into());
        } else {
            score += 3;
        }
    } else if score == 0 {
        return None;
    }
    if c.lifecycle != "active" {
        warnings.push(format!("candidate is {}", c.lifecycle.to_uppercase()));
        score -= 10;
    }
    Some((score, reasons, warnings))
}

impl Inventory {
    /// In-stock drop-in candidates for `sku`, best first. `need` is the quantity required.
    pub fn alternatives(&self, sku: &str, need: f64) -> crate::Result<Vec<Alternative>> {
        let orig = self.part(sku)?;
        let mut st = self.conn.prepare("SELECT sku FROM parts WHERE id <> ?1")?;
        let skus: Vec<String> = st.query_map([orig.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for s in skus {
            let c = self.part(&s)?;
            let Some((mut score, reasons, warnings)) = judge(&orig, &c) else { continue };
            let row = self.stock_row(c)?;
            if row.available <= 0.0 {
                continue;
            }
            let mut warnings = warnings;
            if row.available < need {
                warnings.push(format!("only {} available of {need} needed", row.available));
            } else {
                score += 10;
            }
            out.push(Alternative { sku: row.part.sku.clone(), name: row.part.name.clone(), available: row.available, score, reasons, warnings });
        }
        out.sort_by(|a, b| b.score.cmp(&a.score).then(a.sku.cmp(&b.sku)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::db::tests::{inv, part, stock};
    use crate::PartInput;

    fn cap(sku: &str, v: &str, pkg: &str, volts: f64, tol: f64, d: &str) -> PartInput {
        let mut p = part(sku, "Capacitor", Some(v), Some(pkg));
        p.voltage_v = Some(volts);
        p.tolerance_pct = Some(tol);
        p.dielectric = Some(d.into());
        p
    }

    #[test]
    fn passive_rules() {
        let (mut inv, _) = inv();
        inv.upsert_part(&cap("C-ORIG", "100n", "0402", 16.0, 10.0, "X7R")).unwrap();
        for p in [
            cap("C-BETTER", "0.1uF", "0402", 25.0, 5.0, "X7R"),
            cap("C-SAME", "100nF", "0402", 16.0, 10.0, "X7R"),
            cap("C-LOWV", "100n", "0402", 10.0, 10.0, "X7R"),
            cap("C-Y5V", "100n", "0402", 50.0, 10.0, "Y5V"),
            cap("C-0603", "100n", "0603", 50.0, 10.0, "X7R"),
            cap("C-220N", "220n", "0402", 50.0, 10.0, "X7R"),
            cap("C-NOSTOCK", "100n", "0402", 50.0, 10.0, "C0G"),
        ] {
            inv.upsert_part(&p).unwrap();
        }
        for s in ["C-BETTER", "C-SAME", "C-LOWV", "C-Y5V", "C-0603", "C-220N"] {
            stock(&mut inv, s, 100.0, None);
        }
        let a = inv.alternatives("C-ORIG", 50.0).unwrap();
        let skus: Vec<&str> = a.iter().map(|x| x.sku.as_str()).collect();
        assert_eq!(skus, vec!["C-BETTER", "C-SAME"]);
        assert!(a[0].reasons.iter().any(|r| r.contains("tighter")));
        let a = inv.alternatives("C-ORIG", 500.0).unwrap();
        assert!(a[0].warnings.iter().any(|w| w.contains("only 100")));
    }

    #[test]
    fn ics_need_a_declared_pin_group() {
        let (mut inv, _) = inv();
        let mut ldo = part("XC6206", "Regulator", None, Some("SOT-23"));
        ldo.pin_group = Some("sot23-ldo-gnd-vout-vin".into());
        inv.upsert_part(&ldo).unwrap();
        let mut alt = part("AP2112K", "Regulator", None, Some("SOT-23-5"));
        inv.upsert_part(&alt).unwrap();
        stock(&mut inv, "AP2112K", 5.0, None);
        assert!(inv.alternatives("XC6206", 1.0).unwrap().is_empty(), "no pinout guessing");
        alt.pin_group = Some("sot23-ldo-gnd-vout-vin".into());
        inv.upsert_part(&alt).unwrap();
        let a = inv.alternatives("XC6206", 1.0).unwrap();
        assert_eq!(a[0].sku, "AP2112K");
        assert!(a[0].reasons[0].contains("declared by you"));
    }

    #[test]
    fn fasteners_match_thread_and_length() {
        let (mut inv, _) = inv();
        for (s, f) in [("M3X8-A", "M3x8"), ("M3X8-B", "M3 x 8"), ("M3X10", "M3x10")] {
            let mut p = part(s, "Fastener", None, None);
            p.fastener = Some(f.into());
            inv.upsert_part(&p).unwrap();
            stock(&mut inv, s, 50.0, None);
        }
        let a = inv.alternatives("M3X8-A", 10.0).unwrap();
        assert_eq!(a.iter().map(|x| x.sku.as_str()).collect::<Vec<_>>(), vec!["M3X8-B"]);
    }
}
