//! Blind cycle counting (§3.15.10).
//!
//! Starting an audit snapshots the expected quantity of every lot in scope;
//! the count sheet never shows it. Finishing sets each counted lot to the
//! counted quantity (a ledger entry per difference) and reports the
//! variance against the snapshot. Lots not counted are left alone.

use crate::db::{Event, EventKind, InvError, Inventory};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

/// What the counter sees: no expected quantity.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CountItem {
    pub lot_id: i64,
    pub sku: String,
    pub name: String,
    pub location: Option<String>,
    pub counted: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Variance {
    pub lot_id: i64,
    pub sku: String,
    pub location: Option<String>,
    pub expected: f64,
    pub counted: f64,
    pub variance: f64,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditReport {
    pub audit_id: i64,
    pub scope: String,
    pub counted: usize,
    pub not_counted: Vec<i64>,
    pub variances: Vec<Variance>,
    pub variance_value: f64,
}

impl Inventory {
    /// Start an audit of a location subtree (`""` = everything).
    pub fn start_audit(&mut self, scope: &str) -> crate::Result<(i64, Vec<CountItem>)> {
        let scope = scope.trim().trim_matches('/').to_string();
        let now = self.now();
        let lots: Vec<_> = self
            .all_lots()?
            .into_iter()
            .filter(|l| scope.is_empty() || l.location.as_deref().is_some_and(|p| p == scope || p.starts_with(&format!("{scope}/"))))
            .collect();
        if lots.is_empty() {
            return Err(InvError::Invalid(format!("no stock in '{}'", if scope.is_empty() { "the stockroom" } else { &scope })));
        }
        let tx = self.conn.transaction()?;
        tx.execute("INSERT INTO audits (scope, status, started_ms) VALUES (?1, 'open', ?2)", params![scope, now])?;
        let id = tx.last_insert_rowid();
        for l in &lots {
            tx.execute("INSERT INTO audit_lines (audit_id, lot_id, expected) VALUES (?1,?2,?3)", params![id, l.id, l.quantity])?;
        }
        tx.commit()?;
        Ok((id, self.count_sheet(id)?))
    }

    pub fn count_sheet(&self, audit_id: i64) -> crate::Result<Vec<CountItem>> {
        let mut st = self.conn.prepare(
            "SELECT a.lot_id, p.sku, p.name, loc.path, a.counted FROM audit_lines a JOIN lots l ON l.id = a.lot_id JOIN parts p ON p.id = l.part_id
             LEFT JOIN locations loc ON loc.id = l.location_id WHERE a.audit_id = ?1 ORDER BY loc.path, p.sku",
        )?;
        let v = st
            .query_map([audit_id], |r| Ok(CountItem { lot_id: r.get(0)?, sku: r.get(1)?, name: r.get(2)?, location: r.get(3)?, counted: r.get(4)? }))?
            .collect::<Result<_, _>>()?;
        Ok(v)
    }

    fn open_audit(&self, audit_id: i64) -> crate::Result<String> {
        let (scope, status): (String, String) = self
            .conn
            .query_row("SELECT scope, status FROM audits WHERE id = ?1", [audit_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| InvError::NotFound(format!("no audit #{audit_id}")))?;
        if status != "open" {
            return Err(InvError::Invalid(format!("audit #{audit_id} is {status}")));
        }
        Ok(scope)
    }

    pub fn record_count(&mut self, audit_id: i64, lot_id: i64, counted: f64) -> crate::Result<()> {
        self.open_audit(audit_id)?;
        if counted < 0.0 || !counted.is_finite() {
            return Err(InvError::Invalid("a count cannot be negative".into()));
        }
        let n = self.conn.execute("UPDATE audit_lines SET counted = ?1 WHERE audit_id = ?2 AND lot_id = ?3", params![counted, audit_id, lot_id])?;
        if n == 0 {
            return Err(InvError::NotFound(format!("lot #{lot_id} is not part of audit #{audit_id}")));
        }
        Ok(())
    }

    pub fn finish_audit(&mut self, audit_id: i64) -> crate::Result<AuditReport> {
        let scope = self.open_audit(audit_id)?;
        let mut st = self.conn.prepare("SELECT lot_id, expected, counted FROM audit_lines WHERE audit_id = ?1")?;
        let lines: Vec<(i64, f64, Option<f64>)> = st.query_map([audit_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        drop(st);
        let mut variances = Vec::new();
        let mut not_counted = Vec::new();
        let mut counted_n = 0;
        let reason = format!("cycle count #{audit_id}");
        for (lot_id, expected, counted) in lines {
            let Some(counted) = counted else {
                not_counted.push(lot_id);
                continue;
            };
            counted_n += 1;
            let Ok(lot) = self.lot(lot_id) else { continue };
            self.adjust_lot(&lot, counted - lot.quantity, &reason, None)?;
            if (counted - expected).abs() > 1e-9 {
                let part = self.part_by_id(lot.part_id)?;
                let uc = self.unit_cost(&part)?;
                let now = self.now();
                self.events.push(Event {
                    kind: EventKind::CycleCountMismatch,
                    ts_ms: now,
                    sku: part.sku.clone(),
                    mpn: part.mpn.clone(),
                    previous_quantity: Some(expected),
                    new_quantity: counted,
                    delta: Some(counted - expected),
                    trigger_source: reason.clone(),
                    location_path: lot.location.clone(),
                });
                variances.push(Variance { lot_id, sku: part.sku, location: lot.location, expected, counted, variance: counted - expected, value: uc.map(|c| c * (counted - expected)) });
            }
        }
        let now = self.now();
        self.conn.execute("UPDATE audits SET status = 'finished', finished_ms = ?1 WHERE id = ?2", params![now, audit_id])?;
        let variance_value = variances.iter().filter_map(|v| v.value).sum();
        Ok(AuditReport { audit_id, scope, counted: counted_n, not_counted, variances, variance_value })
    }
}

#[cfg(test)]
mod tests {
    use crate::db::tests::{inv, part};
    use crate::LotInput;

    #[test]
    fn blind_count_reconciles() {
        let (mut inv, _) = inv();
        inv.upsert_part(&part("A", "Misc", None, None)).unwrap();
        inv.upsert_part(&part("B", "Misc", None, None)).unwrap();
        let rec = |inv: &mut crate::Inventory, sku: &str, q: f64, loc: &str| inv.receive(&LotInput { sku: sku.into(), quantity: q, unit_cost: Some(0.5), location: Some(loc.into()), ..Default::default() }, "r").unwrap();
        let a = rec(&mut inv, "A", 10.0, "Lab/D1/B1");
        let b = rec(&mut inv, "B", 5.0, "Lab/D1/B2");
        let other = rec(&mut inv, "A", 7.0, "Shop/Shelf");
        let (id, sheet) = inv.start_audit("Lab/D1").unwrap();
        assert_eq!(sheet.len(), 2);
        let json = serde_json::to_string(&sheet).unwrap();
        assert!(!json.contains("expected") && !json.contains("10.0"), "the sheet is blind: {json}");
        inv.record_count(id, a.id, 8.0).unwrap();
        assert!(inv.record_count(id, other.id, 1.0).is_err(), "out of scope");
        let r = inv.finish_audit(id).unwrap();
        assert_eq!((r.counted, r.not_counted.clone()), (1, vec![b.id]));
        assert_eq!(r.variances[0].variance, -2.0);
        assert!((r.variance_value + 1.0).abs() < 1e-9);
        assert_eq!(inv.lot(a.id).unwrap().quantity, 8.0);
        assert_eq!(inv.lot(b.id).unwrap().quantity, 5.0, "uncounted lots are untouched");
        assert!(inv.record_count(id, a.id, 1.0).is_err(), "finished audits are closed");
        assert!(inv.verify_ledger().unwrap().is_empty());
        assert!(inv.take_events().iter().any(|e| e.kind == crate::EventKind::CycleCountMismatch));
        assert!(inv.start_audit("Nowhere").is_err());
    }
}
