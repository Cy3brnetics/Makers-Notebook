//! JEDEC J-STD-033 moisture sensitivity floor life, bake log and
//! consumable expiry (§3.15.7).
//!
//! Exposure accumulates while a lot's barrier bag is open. Resealing with
//! fresh desiccant pauses the clock (it does not reset it; J-STD-033 allows
//! a reset only for short exposures, which is not modelled). A bake resets
//! exposure to zero.

use crate::db::{Inventory, InvError};
use rusqlite::params;
use serde::Serialize;

/// Floor life at <= 30 °C / 60 % RH. `Some(None)` = unlimited; `Some(Some(0))` = bake before use (MSL 6).
pub fn floor_life_hours(level: &str) -> Option<Option<u64>> {
    Some(match level.trim().to_lowercase().as_str() {
        "1" => None,
        "2" => Some(365 * 24),
        "2a" => Some(4 * 7 * 24),
        "3" => Some(168),
        "4" => Some(72),
        "5" => Some(48),
        "5a" => Some(24),
        "6" => Some(0),
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MslState {
    /// Sealed, or MSL 1.
    Ok,
    /// Open, under 75 % of the floor life.
    Open,
    /// Open, 75 % or more used.
    Warning,
    /// Floor life exceeded: bake before reflow.
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MslStatus {
    pub lot_id: i64,
    pub sku: String,
    pub level: String,
    pub open: bool,
    pub exposure_h: f64,
    pub floor_life_h: Option<u64>,
    pub remaining_h: Option<f64>,
    pub state: MslState,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExpiryAlert {
    pub lot_id: i64,
    pub sku: String,
    pub expires_ms: i64,
    pub days_left: f64,
    pub expired: bool,
}

impl Inventory {
    /// Open a lot's barrier bag: the floor-life clock starts (or resumes).
    pub fn open_bag(&mut self, lot_id: i64) -> crate::Result<MslStatus> {
        let now = self.now();
        self.lot(lot_id)?;
        self.conn.execute("UPDATE lots SET opened_ms = ?1 WHERE id = ?2 AND opened_ms IS NULL", params![now, lot_id])?;
        self.msl_status(lot_id)
    }

    /// Reseal with desiccant: banks the exposure so far and stops the clock.
    pub fn reseal_bag(&mut self, lot_id: i64) -> crate::Result<MslStatus> {
        let now = self.now();
        let lot = self.lot(lot_id)?;
        if let Some(o) = lot.opened_ms {
            self.conn.execute("UPDATE lots SET exposure_ms = exposure_ms + ?1, opened_ms = NULL WHERE id = ?2", params![(now - o).max(0), lot_id])?;
        }
        self.msl_status(lot_id)
    }

    /// Log a bake: exposure resets to zero; an open lot keeps running from now.
    pub fn log_bake(&mut self, lot_id: i64, temp_c: f64, hours: f64) -> crate::Result<MslStatus> {
        if !(20.0..=200.0).contains(&temp_c) || !(hours > 0.0 && hours <= 200.0) {
            return Err(InvError::Invalid("bake temperature 20-200 °C and duration up to 200 h".into()));
        }
        let now = self.now();
        let lot = self.lot(lot_id)?;
        self.conn.execute("INSERT INTO bakes (lot_id, temp_c, hours, ts_ms) VALUES (?1,?2,?3,?4)", params![lot_id, temp_c, hours, now])?;
        self.conn.execute("UPDATE lots SET exposure_ms = 0, opened_ms = CASE WHEN opened_ms IS NULL THEN NULL ELSE ?1 END WHERE id = ?2", params![now, lot.id])?;
        self.msl_status(lot_id)
    }

    pub fn bakes(&self, lot_id: i64) -> crate::Result<Vec<(f64, f64, i64)>> {
        let mut st = self.conn.prepare("SELECT temp_c, hours, ts_ms FROM bakes WHERE lot_id = ?1 ORDER BY ts_ms")?;
        let v = st.query_map([lot_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn msl_status(&self, lot_id: i64) -> crate::Result<MslStatus> {
        let lot = self.lot(lot_id)?;
        let part = self.part_by_id(lot.part_id)?;
        let level = part.msl.clone().unwrap_or_else(|| "1".into());
        let fl = floor_life_hours(&level).flatten();
        let running = lot.opened_ms.map_or(0, |o| (self.now() - o).max(0));
        let exposure_h = (lot.exposure_ms + running) as f64 / 3_600_000.0;
        let open = lot.opened_ms.is_some();
        let (remaining_h, state) = match fl {
            None => (None, MslState::Ok),
            Some(0) => (Some(0.0), if open || exposure_h > 0.0 { MslState::Expired } else { MslState::Ok }),
            Some(h) => {
                let rem = h as f64 - exposure_h;
                let state = if rem <= 0.0 {
                    MslState::Expired
                } else if exposure_h >= 0.75 * h as f64 {
                    MslState::Warning
                } else if open {
                    MslState::Open
                } else {
                    MslState::Ok
                };
                (Some(rem.max(0.0)), state)
            }
        };
        Ok(MslStatus { lot_id, sku: lot.sku, level, open, exposure_h, floor_life_h: fl, remaining_h, state })
    }

    /// Every lot with stock whose part has an MSL above 1 and is open or has exposure.
    pub fn msl_watch(&self) -> crate::Result<Vec<MslStatus>> {
        let mut out = Vec::new();
        for l in self.all_lots()? {
            if l.quantity <= 0.0 || (l.opened_ms.is_none() && l.exposure_ms == 0) {
                continue;
            }
            let s = self.msl_status(l.id)?;
            if s.floor_life_h.is_some() {
                out.push(s);
            }
        }
        out.sort_by(|a, b| a.remaining_h.unwrap_or(f64::MAX).total_cmp(&b.remaining_h.unwrap_or(f64::MAX)));
        Ok(out)
    }

    /// Lots with stock that expire within `days` (or already have).
    pub fn expiring(&self, days: f64) -> crate::Result<Vec<ExpiryAlert>> {
        let now = self.now();
        let horizon = now + (days * 86_400_000.0) as i64;
        let mut out: Vec<ExpiryAlert> = self
            .all_lots()?
            .into_iter()
            .filter(|l| l.quantity > 0.0)
            .filter_map(|l| {
                let e = l.expires_ms?;
                (e <= horizon).then(|| ExpiryAlert { lot_id: l.id, sku: l.sku, expires_ms: e, days_left: (e - now) as f64 / 86_400_000.0, expired: e <= now })
            })
            .collect();
        out.sort_by_key(|a| a.expires_ms);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::db::tests::{inv, part, stock};
    use crate::msl::*;

    #[test]
    fn floor_life_table() {
        assert_eq!(floor_life_hours("1"), Some(None));
        assert_eq!(floor_life_hours("3"), Some(Some(168)));
        assert_eq!(floor_life_hours("5A"), Some(Some(24)));
        assert_eq!(floor_life_hours("6"), Some(Some(0)));
        assert_eq!(floor_life_hours("7"), None);
    }

    #[test]
    fn exposure_accumulates_pauses_and_resets() {
        let (mut inv, clock) = inv();
        let mut p = part("U-QFN", "MCU", None, Some("QFN-32"));
        p.msl = Some("3".into());
        inv.upsert_part(&p).unwrap();
        let lot = stock(&mut inv, "U-QFN", 10.0, None);
        assert_eq!(inv.msl_status(lot.id).unwrap().state, MslState::Ok);
        inv.open_bag(lot.id).unwrap();
        clock.advance_h(100.0);
        let s = inv.msl_status(lot.id).unwrap();
        assert_eq!(s.state, MslState::Open);
        assert!((s.remaining_h.unwrap() - 68.0).abs() < 1e-6);
        inv.reseal_bag(lot.id).unwrap();
        clock.advance_h(1000.0); // sealed: no exposure
        inv.open_bag(lot.id).unwrap();
        clock.advance_h(30.0);
        assert_eq!(inv.msl_status(lot.id).unwrap().state, MslState::Warning);
        clock.advance_h(40.0);
        assert_eq!(inv.msl_status(lot.id).unwrap().state, MslState::Expired);
        assert_eq!(inv.msl_watch().unwrap().len(), 1);
        let after = inv.log_bake(lot.id, 125.0, 24.0).unwrap();
        assert_eq!(after.state, MslState::Open);
        assert!(after.exposure_h.abs() < 1e-9);
        assert_eq!(inv.bakes(lot.id).unwrap().len(), 1);
        assert!(inv.log_bake(lot.id, 500.0, 1.0).is_err());
    }

    #[test]
    fn expiry_alerts() {
        let (mut inv, clock) = inv();
        inv.upsert_part(&part("PASTE", "Solder paste", None, None)).unwrap();
        let now = inv.now();
        inv.receive(&crate::LotInput { sku: "PASTE".into(), quantity: 1.0, expires_ms: Some(now + 10 * 86_400_000), ..Default::default() }, "r").unwrap();
        assert!(inv.expiring(5.0).unwrap().is_empty());
        let a = inv.expiring(30.0).unwrap();
        assert_eq!(a.len(), 1);
        assert!(!a[0].expired);
        clock.advance_h(24.0 * 11.0);
        assert!(inv.expiring(0.0).unwrap()[0].expired);
    }
}
