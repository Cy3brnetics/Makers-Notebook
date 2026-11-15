//! Kit buildability, reservations, builds and scrap (§3.15.3, §3.15.10).
//!
//! A build moves `planned -> prototype -> built`:
//! - `prototype` reserves the parts (reservations keep other builds from counting them as available);
//! - `built` consumes them from stock, oldest lots first, in one go per part.
//!
//! Cost: the quantity-weighted average of on-hand lots that carry a cost,
//! else the part's list cost. Unknown costs are reported, never guessed.

use crate::bom::{Flat, PartKey};
use crate::db::{Event, EventKind, InvError, Inventory, Part};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanLine {
    pub key: PartKey,
    /// `None`: no part in the stockroom matches this key.
    pub sku: Option<String>,
    pub name: Option<String>,
    pub per_unit: f64,
    pub need: f64,
    pub on_hand: f64,
    /// Reserved by other builds.
    pub reserved_other: f64,
    pub available: f64,
    pub short: f64,
    /// Units this line alone allows.
    pub units_possible: Option<u64>,
    pub unit_cost: Option<f64>,
    pub line_cost: Option<f64>,
    pub lifecycle: Option<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub units: u64,
    pub max_units: u64,
    pub lines: Vec<PlanLine>,
    /// SKUs that limit `max_units`.
    pub bottlenecks: Vec<String>,
    pub unknown: Vec<String>,
    pub unit_cost: f64,
    /// Lines whose cost is unknown (left out of `unit_cost`).
    pub cost_unknown: Vec<String>,
    /// Parts that are NRND, EOL or obsolete.
    pub lifecycle_warnings: Vec<String>,
    /// Cost per unit at 1, 10, 100 and 1000 units, using `params.price_breaks` when present.
    pub cost_tiers: Vec<(u64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildLine {
    pub sku: String,
    pub per_unit: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Build {
    pub id: i64,
    pub project: String,
    pub bom: String,
    pub variant: Option<String>,
    pub units: u64,
    /// planned | prototype | built | cancelled
    pub status: String,
    pub lines: Vec<BuildLine>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScrapStat {
    pub sku: String,
    pub scrapped: f64,
    pub used_in_builds: f64,
    /// scrapped / (scrapped + used)
    pub failure_rate: f64,
    pub cost: f64,
    pub causes: Vec<(String, f64)>,
}

/// `params.price_breaks = [[qty, unit price], ...]`: price for an order of `qty`.
fn break_price(part: &Part, qty: f64) -> Option<f64> {
    let br = part.params.get("price_breaks")?.as_array()?;
    let mut best: Option<(f64, f64)> = None;
    for b in br {
        let (q, p) = (b.get(0)?.as_f64()?, b.get(1)?.as_f64()?);
        if q <= qty && best.is_none_or(|(bq, _)| q > bq) {
            best = Some((q, p));
        }
    }
    best.map(|b| b.1)
}

impl Inventory {
    pub fn resolve_key(&self, key: &PartKey) -> crate::Result<Option<Part>> {
        match key {
            PartKey::Sku(s) => self.find_part(s),
            PartKey::Mpn(m) => self.find_by_mpn(m),
        }
    }

    /// Weighted average cost of stock on hand, else list cost.
    pub fn unit_cost(&self, part: &Part) -> crate::Result<Option<f64>> {
        let (q, c): (f64, f64) = self.conn.query_row(
            "SELECT coalesce(sum(quantity),0), coalesce(sum(quantity*unit_cost),0) FROM lots WHERE part_id = ?1 AND quantity > 0 AND unit_cost IS NOT NULL",
            [part.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(if q > 0.0 { Some(c / q) } else { part.unit_cost })
    }

    /// How many units the stockroom can build, and what is short for `units`.
    /// `exclude_project`: reservations of this key do not count against it (its own build).
    pub fn plan(&self, flat: &Flat, units: u64, exclude_project: Option<&str>) -> crate::Result<Plan> {
        let mut lines = Vec::new();
        let mut unknown = Vec::new();
        let mut cost_unknown = Vec::new();
        let mut lifecycle_warnings = Vec::new();
        let mut unit_cost = 0.0;
        let mut tiers = vec![(1u64, 0.0f64), (10, 0.0), (100, 0.0), (1000, 0.0)];
        for (key, &per) in &flat.lines {
            let sources = flat.sources.get(key).cloned().unwrap_or_default();
            let Some(part) = self.resolve_key(key)? else {
                unknown.push(key.to_string());
                lines.push(PlanLine { key: key.clone(), sku: None, name: None, per_unit: per, need: per * units as f64, on_hand: 0.0, reserved_other: 0.0, available: 0.0, short: per * units as f64, units_possible: Some(0), unit_cost: None, line_cost: None, lifecycle: None, sources });
                continue;
            };
            let on_hand = self.on_hand(part.id)?;
            let reserved_other = self.reserved(part.id, exclude_project)?;
            let available = on_hand - reserved_other;
            let need = per * units as f64;
            let uc = self.unit_cost(&part)?;
            match uc {
                Some(c) => unit_cost += c * per,
                None => cost_unknown.push(part.sku.clone()),
            }
            for t in tiers.iter_mut() {
                let price = break_price(&part, per * t.0 as f64).or(uc).unwrap_or(0.0);
                t.1 += price * per;
            }
            if part.lifecycle != "active" {
                lifecycle_warnings.push(format!("{} is {}", part.sku, part.lifecycle.to_uppercase()));
            }
            lines.push(PlanLine {
                key: key.clone(),
                sku: Some(part.sku.clone()),
                name: Some(part.name.clone()),
                per_unit: per,
                need,
                on_hand,
                reserved_other,
                available,
                short: (need - available.max(0.0)).max(0.0),
                units_possible: Some((available.max(0.0) / per + 1e-9).floor() as u64),
                unit_cost: uc,
                line_cost: uc.map(|c| c * need),
                lifecycle: Some(part.lifecycle.clone()),
                sources,
            });
        }
        let max_units = lines.iter().filter_map(|l| l.units_possible).min().unwrap_or(0);
        let bottlenecks = if lines.is_empty() {
            vec![]
        } else {
            lines.iter().filter(|l| l.units_possible == Some(max_units)).map(|l| l.sku.clone().unwrap_or_else(|| l.key.to_string())).collect()
        };
        Ok(Plan { units, max_units, lines, bottlenecks, unknown, unit_cost, cost_unknown, lifecycle_warnings, cost_tiers: tiers })
    }

    // ------------------------------------------------------------ builds

    pub fn create_build(&mut self, project: &str, bom: &str, variant: Option<&str>, units: u64, flat: &Flat) -> crate::Result<Build> {
        if units == 0 || units > 100_000 {
            return Err(InvError::Invalid("units must be 1-100000".into()));
        }
        let plan = self.plan(flat, units, None)?;
        if !plan.unknown.is_empty() {
            return Err(InvError::Invalid(format!("the BOM names parts that are not in the stockroom: {}", plan.unknown.join(", "))));
        }
        let lines: Vec<BuildLine> = plan.lines.iter().map(|l| BuildLine { sku: l.sku.clone().unwrap_or_default(), per_unit: l.per_unit }).collect();
        let now = self.now();
        self.conn.execute(
            "INSERT INTO builds (project, bom, variant, units, status, lines, created_ms, updated_ms) VALUES (?1,?2,?3,?4,'planned',?5,?6,?6)",
            params![project, bom, variant, units as i64, serde_json::to_string(&lines).expect("serialize"), now],
        )?;
        self.build(self.conn.last_insert_rowid())
    }

    pub fn build(&self, id: i64) -> crate::Result<Build> {
        self.conn
            .query_row("SELECT id, project, bom, variant, units, status, lines, created_ms, updated_ms FROM builds WHERE id = ?1", [id], |r| {
                Ok(Build {
                    id: r.get(0)?,
                    project: r.get(1)?,
                    bom: r.get(2)?,
                    variant: r.get(3)?,
                    units: r.get::<_, i64>(4)? as u64,
                    status: r.get(5)?,
                    lines: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                    created_ms: r.get(7)?,
                    updated_ms: r.get(8)?,
                })
            })
            .optional()?
            .ok_or_else(|| InvError::NotFound(format!("no build #{id}")))
    }

    pub fn builds(&self, project: Option<&str>) -> crate::Result<Vec<Build>> {
        let mut st = self.conn.prepare("SELECT id FROM builds WHERE (?1 IS NULL OR project = ?1) ORDER BY id DESC")?;
        let ids: Vec<i64> = st.query_map([project], |r| r.get(0))?.collect::<Result<_, _>>()?;
        ids.into_iter().map(|id| self.build(id)).collect()
    }

    fn build_key(id: i64) -> String {
        format!("build:{id}")
    }

    fn flat_of(b: &Build) -> Flat {
        let mut f = Flat::default();
        for l in &b.lines {
            *f.lines.entry(PartKey::Sku(l.sku.clone())).or_insert(0.0) += l.per_unit;
        }
        f
    }

    pub fn build_plan(&self, id: i64) -> crate::Result<Plan> {
        let b = self.build(id)?;
        self.plan(&Self::flat_of(&b), b.units, Some(&Self::build_key(id)))
    }

    fn set_status(&mut self, id: i64, status: &str) -> crate::Result<()> {
        let now = self.now();
        self.conn.execute("UPDATE builds SET status = ?1, updated_ms = ?2 WHERE id = ?3", params![status, now, id])?;
        Ok(())
    }

    /// `planned -> prototype`: reserve every line. Refuses when short unless `allow_short`.
    pub fn reserve_build(&mut self, id: i64, allow_short: bool) -> crate::Result<Plan> {
        let b = self.build(id)?;
        if b.status != "planned" && b.status != "prototype" {
            return Err(InvError::Invalid(format!("build #{id} is {}", b.status)));
        }
        let plan = self.build_plan(id)?;
        let short: Vec<String> = plan.lines.iter().filter(|l| l.short > 0.0).map(|l| format!("{} (short {})", l.sku.clone().unwrap_or_default(), l.short)).collect();
        if !short.is_empty() && !allow_short {
            return Err(InvError::Insufficient(short.join(", ")));
        }
        let key = Self::build_key(id);
        let now = self.now();
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM reservations WHERE project = ?1", [&key])?;
        for l in &plan.lines {
            let part_id: i64 = tx.query_row("SELECT id FROM parts WHERE sku = ?1", [l.sku.as_deref().unwrap_or("")], |r| r.get(0))?;
            tx.execute("INSERT INTO reservations (project, part_id, quantity, ts_ms) VALUES (?1,?2,?3,?4)", params![key, part_id, l.need, now])?;
        }
        tx.commit()?;
        self.set_status(id, "prototype")?;
        for l in &plan.lines {
            self.events.push(Event {
                kind: EventKind::BomReserved,
                ts_ms: now,
                sku: l.sku.clone().unwrap_or_default(),
                mpn: None,
                previous_quantity: None,
                new_quantity: l.need,
                delta: Some(l.need),
                trigger_source: format!("{key} ({})", b.project),
                location_path: None,
            });
        }
        Ok(plan)
    }

    /// `prototype -> planned`: drop the reservations.
    pub fn release_build(&mut self, id: i64) -> crate::Result<()> {
        let b = self.build(id)?;
        let key = Self::build_key(id);
        let n = self.conn.execute("DELETE FROM reservations WHERE project = ?1", [&key])?;
        if b.status == "prototype" {
            self.set_status(id, "planned")?;
        }
        if n > 0 {
            let now = self.now();
            for l in &b.lines {
                self.events.push(Event { kind: EventKind::BomReserved, ts_ms: now, sku: l.sku.clone(), mpn: None, previous_quantity: None, new_quantity: 0.0, delta: None, trigger_source: format!("{key} released"), location_path: None });
            }
        }
        Ok(())
    }

    /// `-> built`: consume everything, all or nothing. Short stock is refused unless `force`.
    pub fn complete_build(&mut self, id: i64, force: bool) -> crate::Result<f64> {
        let b = self.build(id)?;
        if b.status == "built" || b.status == "cancelled" {
            return Err(InvError::Invalid(format!("build #{id} is already {}", b.status)));
        }
        let key = Self::build_key(id);
        // Check everything first so a build never half-completes.
        let plan = self.build_plan(id)?;
        let short: Vec<String> = plan.lines.iter().filter(|l| l.need > l.on_hand + 1e-9).map(|l| format!("{} (need {}, have {})", l.sku.clone().unwrap_or_default(), l.need, l.on_hand)).collect();
        if !short.is_empty() && !force {
            return Err(InvError::Insufficient(short.join(", ")));
        }
        let mut cost = 0.0;
        let reason = format!("build #{id}");
        let project = format!("{key} {}", b.project);
        for l in &b.lines {
            for (_, n, c) in self.consume(&l.sku, l.per_unit * b.units as f64, &reason, Some(&project), force)? {
                cost += n * c.unwrap_or(0.0);
            }
        }
        self.conn.execute("DELETE FROM reservations WHERE project = ?1", [&key])?;
        self.set_status(id, "built")?;
        Ok(cost)
    }

    pub fn cancel_build(&mut self, id: i64) -> crate::Result<()> {
        let b = self.build(id)?;
        if b.status == "built" {
            return Err(InvError::Invalid(format!("build #{id} is built; its stock is already used")));
        }
        self.release_build(id)?;
        self.set_status(id, "cancelled")
    }

    // ------------------------------------------------------------- scrap

    /// Record damaged parts ("magic smoke"). They leave stock unless `from_stock` is false
    /// (already deducted, e.g. counted after a build).
    pub fn record_scrap(&mut self, sku: &str, qty: f64, cause: &str, note: Option<&str>, project: Option<&str>, from_stock: bool) -> crate::Result<f64> {
        if cause.trim().is_empty() {
            return Err(InvError::Invalid("give a cause (bridge, overvoltage, ESD, dropped, ...)".into()));
        }
        let part = self.part(sku)?;
        let cost = if from_stock {
            self.consume(sku, qty, &format!("scrap: {}", cause.trim()), project, true)?.iter().map(|(_, n, c)| n * c.unwrap_or(0.0)).sum()
        } else {
            self.unit_cost(&part)?.unwrap_or(0.0) * qty
        };
        let now = self.now();
        self.conn.execute(
            "INSERT INTO scrap (part_id, quantity, cause, note, project, cost, ts_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![part.id, qty, cause.trim().to_lowercase(), note, project, cost, now],
        )?;
        Ok(cost)
    }

    /// Yield per part: scrap against what builds consumed.
    pub fn scrap_stats(&self) -> crate::Result<Vec<ScrapStat>> {
        let mut st = self.conn.prepare(
            "SELECT p.sku, sum(s.quantity), sum(s.cost),
                (SELECT coalesce(-sum(delta),0) FROM ledger WHERE part_id = p.id AND reason LIKE 'build #%')
             FROM scrap s JOIN parts p ON p.id = s.part_id GROUP BY p.id ORDER BY sum(s.cost) DESC",
        )?;
        let rows: Vec<(String, f64, f64, f64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for (sku, scrapped, cost, used) in rows {
            let mut cs = self.conn.prepare("SELECT cause, sum(quantity) FROM scrap s JOIN parts p ON p.id = s.part_id WHERE p.sku = ?1 GROUP BY cause ORDER BY sum(quantity) DESC")?;
            let causes = cs.query_map([&sku], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
            out.push(ScrapStat { failure_rate: scrapped / (scrapped + used).max(1e-12), sku, scrapped, used_in_builds: used, cost, causes });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::bom::{Flat, PartKey};
    use crate::db::tests::{inv, part, stock};
    use crate::db::InvError;

    fn flat(items: &[(&str, f64)]) -> Flat {
        let mut f = Flat::default();
        for (s, q) in items {
            f.lines.insert(PartKey::Sku(s.to_string()), *q);
        }
        f
    }

    #[test]
    fn buildability_and_bottlenecks() {
        let (mut inv, _) = inv();
        for s in ["SCREW", "MCU", "PCB"] {
            inv.upsert_part(&part(s, "Misc", None, None)).unwrap();
        }
        stock(&mut inv, "SCREW", 36.0, Some(0.05));
        stock(&mut inv, "MCU", 2.0, Some(1.0));
        stock(&mut inv, "PCB", 10.0, None);
        let f = flat(&[("SCREW", 8.0), ("MCU", 1.0), ("PCB", 1.0), ("GHOST", 1.0)]);
        let p = inv.plan(&f, 10, None).unwrap();
        assert_eq!(p.max_units, 0, "an unknown part blocks the build");
        assert_eq!(p.unknown, vec!["GHOST"]);
        let f = flat(&[("SCREW", 8.0), ("MCU", 1.0), ("PCB", 1.0)]);
        let p = inv.plan(&f, 10, None).unwrap();
        assert_eq!(p.max_units, 2);
        assert_eq!(p.bottlenecks, vec!["MCU"]);
        let screw = p.lines.iter().find(|l| l.sku.as_deref() == Some("SCREW")).unwrap();
        assert_eq!((screw.need, screw.short, screw.units_possible), (80.0, 44.0, Some(4)));
        assert!((p.unit_cost - 1.4).abs() < 1e-9);
        assert_eq!(p.cost_unknown, vec!["PCB"]);
    }

    #[test]
    fn reserve_complete_and_concurrent_builds() {
        let (mut inv, _) = inv();
        inv.upsert_part(&part("MCU", "Misc", None, None)).unwrap();
        stock(&mut inv, "MCU", 3.0, Some(2.0));
        let f = flat(&[("MCU", 1.0)]);
        let a = inv.create_build("rover", "bom.md", None, 2, &f).unwrap();
        let b = inv.create_build("drone", "bom.md", None, 2, &f).unwrap();
        inv.reserve_build(a.id, false).unwrap();
        assert_eq!(inv.stock("MCU").unwrap().available, 1.0);
        // The second build sees only what is left.
        assert!(matches!(inv.reserve_build(b.id, false), Err(InvError::Insufficient(_))));
        assert_eq!(inv.build_plan(b.id).unwrap().max_units, 1);
        // Its own reservation does not count against build a.
        assert_eq!(inv.build_plan(a.id).unwrap().max_units, 3);
        let cost = inv.complete_build(a.id, false).unwrap();
        assert!((cost - 4.0).abs() < 1e-9);
        assert_eq!(inv.build(a.id).unwrap().status, "built");
        assert_eq!(inv.stock("MCU").unwrap().on_hand, 1.0);
        assert_eq!(inv.stock("MCU").unwrap().reserved, 0.0);
        assert!(inv.complete_build(a.id, false).is_err());
        assert!(matches!(inv.complete_build(b.id, false), Err(InvError::Insufficient(_))));
        assert_eq!(inv.stock("MCU").unwrap().on_hand, 1.0, "a refused build changes nothing");
        inv.cancel_build(b.id).unwrap();
        assert!(inv.cancel_build(a.id).is_err());
        assert!(inv.verify_ledger().unwrap().is_empty());
        let ev = inv.take_events();
        assert!(ev.iter().any(|e| e.kind == crate::EventKind::BomReserved));
    }

    #[test]
    fn complete_is_all_or_nothing() {
        let (mut inv, _) = inv();
        inv.upsert_part(&part("A", "Misc", None, None)).unwrap();
        inv.upsert_part(&part("B", "Misc", None, None)).unwrap();
        stock(&mut inv, "A", 10.0, None);
        stock(&mut inv, "B", 1.0, None);
        let id = inv.create_build("p", "bom.md", None, 2, &flat(&[("A", 1.0), ("B", 1.0)])).unwrap().id;
        assert!(inv.complete_build(id, false).is_err());
        assert_eq!(inv.stock("A").unwrap().on_hand, 10.0, "A must not be consumed when B is short");
        inv.complete_build(id, true).unwrap();
        assert_eq!(inv.stock("B").unwrap().on_hand, -1.0);
    }

    #[test]
    fn price_breaks_and_lifecycle() {
        let (mut inv, _) = inv();
        let mut p = part("R", "Resistor", Some("10k"), None);
        p.unit_cost = Some(0.10);
        p.lifecycle = Some("nrnd".into());
        p.params = Some(serde_json::json!({"price_breaks": [[1, 0.10], [100, 0.02], [1000, 0.005]]}));
        inv.upsert_part(&p).unwrap();
        let plan = inv.plan(&flat(&[("R", 10.0)]), 1, None).unwrap();
        assert_eq!(plan.lifecycle_warnings, vec!["R is NRND"]);
        let t: Vec<f64> = plan.cost_tiers.iter().map(|t| (t.1 * 1000.0).round() / 1000.0).collect();
        assert_eq!(t, vec![1.0, 0.2, 0.05, 0.05], "10, 100, 1000, 10000 resistors");
    }

    #[test]
    fn scrap_and_failure_rate() {
        let (mut inv, _) = inv();
        inv.upsert_part(&part("MOSFET", "Transistor", None, None)).unwrap();
        stock(&mut inv, "MOSFET", 20.0, Some(0.5));
        let id = inv.create_build("p", "b", None, 8, &flat(&[("MOSFET", 1.0)])).unwrap().id;
        inv.complete_build(id, false).unwrap();
        let c = inv.record_scrap("MOSFET", 2.0, "Overvoltage", Some("12 V on gate"), Some("p"), true).unwrap();
        assert!((c - 1.0).abs() < 1e-9);
        assert!(inv.record_scrap("MOSFET", 1.0, " ", None, None, true).is_err());
        let s = &inv.scrap_stats().unwrap()[0];
        assert_eq!((s.scrapped, s.used_in_builds), (2.0, 8.0));
        assert!((s.failure_rate - 0.2).abs() < 1e-9);
        assert_eq!(s.causes, vec![("overvoltage".to_string(), 2.0)]);
        assert_eq!(inv.stock("MOSFET").unwrap().on_hand, 10.0);
    }
}
