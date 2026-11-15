//! Filament and resin spools (§3.15.8): weight tracking, NFC tag lookup,
//! multi-material slot mapping and deduction after a print.

use crate::db::{Event, EventKind, InvError, Inventory};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

pub const DEPLETED_G: f64 = 50.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SpoolInput {
    pub material: String,
    #[serde(default)]
    pub brand: Option<String>,
    #[serde(default)]
    pub color_name: Option<String>,
    #[serde(default)]
    pub color_hex: Option<String>,
    #[serde(default)]
    pub diameter_mm: Option<f64>,
    pub initial_g: f64,
    #[serde(default)]
    pub remaining_g: Option<f64>,
    #[serde(default)]
    pub tare_g: Option<f64>,
    #[serde(default)]
    pub nfc_uid: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    /// Link to another system, e.g. `spoolman:7`.
    #[serde(default)]
    pub external_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Spool {
    pub id: i64,
    pub material: String,
    pub brand: Option<String>,
    pub color_name: Option<String>,
    pub color_hex: Option<String>,
    pub diameter_mm: f64,
    pub initial_g: f64,
    pub remaining_g: f64,
    pub tare_g: Option<f64>,
    pub nfc_uid: Option<String>,
    pub location: Option<String>,
    /// AMS / MMU slot, e.g. `AMS1-3`.
    pub slot: Option<String>,
    pub external_id: Option<String>,
}

const SEL: &str = "SELECT s.id, s.material, s.brand, s.color_name, s.color_hex, s.diameter_mm, s.initial_g, s.remaining_g, s.tare_g, s.nfc_uid, loc.path, s.slot, s.external_id FROM spools s LEFT JOIN locations loc ON loc.id = s.location_id";

fn row(r: &Row) -> rusqlite::Result<Spool> {
    Ok(Spool {
        id: r.get(0)?,
        material: r.get(1)?,
        brand: r.get(2)?,
        color_name: r.get(3)?,
        color_hex: r.get(4)?,
        diameter_mm: r.get(5)?,
        initial_g: r.get(6)?,
        remaining_g: r.get(7)?,
        tare_g: r.get(8)?,
        nfc_uid: r.get(9)?,
        location: r.get(10)?,
        slot: r.get(11)?,
        external_id: r.get(12)?,
    })
}

/// Density in g/cm³ for converting extruded length to grams.
pub fn density(material: &str) -> f64 {
    match material.to_uppercase().as_str() {
        m if m.starts_with("PLA") => 1.24,
        m if m.starts_with("PETG") => 1.27,
        m if m.starts_with("ABS") => 1.04,
        m if m.starts_with("ASA") => 1.07,
        m if m.starts_with("TPU") => 1.21,
        m if m.starts_with("PC") => 1.20,
        m if m.contains("NYLON") || m.starts_with("PA") => 1.14,
        _ => 1.24,
    }
}

/// Grams of filament for `length_mm` extruded.
pub fn grams_for_length(material: &str, diameter_mm: f64, length_mm: f64) -> f64 {
    let r_cm = diameter_mm / 20.0;
    std::f64::consts::PI * r_cm * r_cm * (length_mm / 10.0) * density(material)
}

impl Inventory {
    pub fn add_spool(&mut self, s: &SpoolInput) -> crate::Result<Spool> {
        if s.material.trim().is_empty() || !(s.initial_g > 0.0) {
            return Err(InvError::Invalid("material and a positive initial weight are required".into()));
        }
        if let Some(h) = &s.color_hex {
            let h = h.trim_start_matches('#');
            if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(InvError::Invalid(format!("'{h}' is not a #RRGGBB colour")));
            }
        }
        let loc = match s.location.as_deref().filter(|l| !l.trim().is_empty()) {
            Some(p) => Some(match self.location(p) {
                Ok(l) => l.id,
                Err(_) => self.upsert_location(&crate::LocationInput { path: p.into(), kind: Some("shelf".into()), ..Default::default() })?.id,
            }),
            None => None,
        };
        let now = self.now();
        self.conn.execute(
            "INSERT INTO spools (material, brand, color_name, color_hex, diameter_mm, initial_g, remaining_g, tare_g, nfc_uid, location_id, created_ms, external_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                s.material.trim().to_uppercase(),
                s.brand,
                s.color_name,
                s.color_hex.as_ref().map(|h| format!("#{}", h.trim_start_matches('#').to_uppercase())),
                s.diameter_mm.unwrap_or(1.75),
                s.initial_g,
                s.remaining_g.unwrap_or(s.initial_g),
                s.tare_g,
                s.nfc_uid.as_ref().map(|u| u.to_uppercase().replace([':', ' '], "")),
                loc,
                now,
                s.external_id.as_deref().map(str::trim).filter(|x| !x.is_empty())
            ],
        )?;
        self.spool(self.conn.last_insert_rowid())
    }

    pub fn spool(&self, id: i64) -> crate::Result<Spool> {
        self.conn.query_row(&format!("{SEL} WHERE s.id = ?1"), [id], row).optional()?.ok_or_else(|| InvError::NotFound(format!("no spool #{id}")))
    }

    pub fn spools(&self) -> crate::Result<Vec<Spool>> {
        let mut st = self.conn.prepare(&format!("{SEL} ORDER BY s.material, s.color_name"))?;
        let v = st.query_map([], row)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    /// Look up a spool by the UID read from its NFC/RFID tag.
    pub fn spool_by_tag(&self, uid: &str) -> crate::Result<Option<Spool>> {
        let u = uid.to_uppercase().replace([':', ' '], "");
        Ok(self.conn.query_row(&format!("{SEL} WHERE s.nfc_uid = ?1"), [u], row).optional()?)
    }

    pub fn spool_by_external(&self, ext: &str) -> crate::Result<Option<Spool>> {
        Ok(self.conn.query_row(&format!("{SEL} WHERE s.external_id = ?1"), [ext], row).optional()?)
    }

    /// Update the remaining weight from an external system (no events below the threshold twice).
    pub fn sync_spool_remaining(&mut self, id: i64, grams: f64, source: &str) -> crate::Result<Spool> {
        let s = self.spool(id)?;
        self.set_remaining(&s, grams.max(0.0), source)
    }

    /// Link a tag UID to a spool (the UID read by an NFC reader).
    pub fn set_spool_tag(&mut self, id: i64, uid: Option<&str>) -> crate::Result<Spool> {
        self.spool(id)?;
        let u = uid.map(|u| u.to_uppercase().replace([':', ' '], "")).filter(|u| !u.is_empty());
        self.conn.execute("UPDATE spools SET nfc_uid = ?1 WHERE id = ?2", params![u, id])?;
        self.spool(id)
    }

    /// Put a spool in a multi-material slot; any spool already there is unloaded.
    pub fn assign_slot(&mut self, id: i64, slot: Option<&str>) -> crate::Result<Spool> {
        self.spool(id)?;
        let slot = slot.map(str::trim).filter(|s| !s.is_empty());
        if let Some(s) = slot {
            self.conn.execute("UPDATE spools SET slot = NULL WHERE slot = ?1", [s])?;
        }
        self.conn.execute("UPDATE spools SET slot = ?1 WHERE id = ?2", params![slot, id])?;
        self.spool(id)
    }

    /// Weigh a spool on the scale (gross weight); needs the tare.
    pub fn weigh_spool(&mut self, id: i64, gross_g: f64) -> crate::Result<Spool> {
        let s = self.spool(id)?;
        let tare = s.tare_g.ok_or_else(|| InvError::Invalid("set the empty spool weight (tare) first".into()))?;
        self.set_remaining(&s, (gross_g - tare).max(0.0), "weighed")
    }

    /// Deduct grams used by a print (from the slicer estimate or `grams_for_length`).
    pub fn deduct_spool(&mut self, id: i64, grams: f64, source: &str) -> crate::Result<Spool> {
        if !(grams > 0.0) {
            return Err(InvError::Invalid("grams must be positive".into()));
        }
        let s = self.spool(id)?;
        self.set_remaining(&s, (s.remaining_g - grams).max(0.0), source)
    }

    fn set_remaining(&mut self, s: &Spool, g: f64, source: &str) -> crate::Result<Spool> {
        self.conn.execute("UPDATE spools SET remaining_g = ?1 WHERE id = ?2", params![g, s.id])?;
        if g < DEPLETED_G && s.remaining_g >= DEPLETED_G {
            let now = self.now();
            self.events.push(Event {
                kind: EventKind::SpoolDepleted,
                ts_ms: now,
                sku: format!("spool:{}", s.id),
                mpn: None,
                previous_quantity: Some(s.remaining_g),
                new_quantity: g,
                delta: Some(g - s.remaining_g),
                trigger_source: source.into(),
                location_path: s.slot.clone().or(s.location.clone()),
            });
        }
        self.spool(s.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::inv;

    #[test]
    fn spool_lifecycle() {
        let (mut inv, _) = inv();
        let s = inv.add_spool(&SpoolInput { material: "pla".into(), color_hex: Some("ff8800".into()), initial_g: 1000.0, tare_g: Some(250.0), nfc_uid: Some("04:a2:b3:c4".into()), location: Some("Shelf/Dry box".into()), ..Default::default() }).unwrap();
        assert_eq!((s.material.as_str(), s.color_hex.as_deref()), ("PLA", Some("#FF8800")));
        assert_eq!(inv.spool_by_tag("04A2B3C4").unwrap().unwrap().id, s.id);
        let b = inv.add_spool(&SpoolInput { material: "PETG".into(), initial_g: 1000.0, ..Default::default() }).unwrap();
        inv.assign_slot(s.id, Some("AMS1-1")).unwrap();
        inv.assign_slot(b.id, Some("AMS1-1")).unwrap();
        assert_eq!(inv.spool(s.id).unwrap().slot, None, "one spool per slot");
        let w = inv.weigh_spool(s.id, 900.0).unwrap();
        assert_eq!(w.remaining_g, 650.0);
        assert!(inv.weigh_spool(b.id, 900.0).is_err(), "no tare");
        inv.deduct_spool(s.id, 610.0, "on_print_finish").unwrap();
        let ev = inv.take_events();
        assert_eq!(ev.iter().filter(|e| e.kind == EventKind::SpoolDepleted).count(), 1);
        assert_eq!(inv.deduct_spool(s.id, 100.0, "x").unwrap().remaining_g, 0.0);
        assert!(inv.take_events().is_empty(), "depleted fires once");
        assert!(inv.add_spool(&SpoolInput { material: "PLA".into(), color_hex: Some("zz".into()), initial_g: 1.0, ..Default::default() }).is_err());
        // 1 m of 1.75 mm PLA is about 2.98 g.
        assert!((grams_for_length("PLA", 1.75, 1000.0) - 2.98).abs() < 0.01);
    }
}
