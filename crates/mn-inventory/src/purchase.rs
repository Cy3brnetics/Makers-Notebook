use crate::{InvError, Inventory, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Deserialize)]
pub struct Line {
    pub sku: String,
    pub supplier_part: i64,
    pub quantity: f64,
}

#[derive(Debug, Serialize)]
pub struct Draft {
    pub id: String,
    pub site: String,
    pub supplier: i64,
    pub lines: Vec<Line>,
    pub status: String,
    pub detail: String,
}

impl Inventory {
    pub fn save_purchase_batch(
        &mut self,
        site: &str,
        groups: BTreeMap<i64, Vec<Line>>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (supplier, lines) in groups {
            let encoded =
                serde_json::to_string(&lines).map_err(|e| InvError::Invalid(e.to_string()))?;
            tx.execute(
                "INSERT INTO purchase_drafts(id,site,supplier,lines,status)
                VALUES(lower(hex(randomblob(16))),?1,?2,?3,'draft')
                ON CONFLICT(site,supplier) WHERE status='draft' DO NOTHING",
                params![site, supplier, encoded],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn purchase_drafts(&self) -> Result<Vec<Draft>> {
        let mut stmt = self.conn.prepare(
            "SELECT id,site,supplier,lines,status,detail FROM purchase_drafts ORDER BY rowid DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, String>(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.map(|row| {
            let (id, site, supplier, encoded, status, detail) = row?;
            let lines =
                serde_json::from_str(&encoded).map_err(|e| InvError::Invalid(e.to_string()))?;
            Ok(Draft {
                id,
                site,
                supplier,
                lines,
                status,
                detail,
            })
        })
        .collect()
    }

    pub fn purchase_transition(&self, id: &str, from: &str, to: &str, detail: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE purchase_drafts SET status=?1,detail=?2 WHERE id=?3 AND status=?4",
            params![to, detail, id, from],
        )?;
        if changed == 0 {
            return Err(InvError::Invalid(
                "Order changed. Refresh the order list.".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purchase_batches_survive_reopen_and_preserve_open_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inventory.db");
        let batch = |supplier, quantity| {
            (
                supplier,
                vec![Line {
                    sku: "R1".into(),
                    supplier_part: 17,
                    quantity,
                }],
            )
        };
        let mut db = Inventory::open(&path).unwrap();
        db.save_purchase_batch("site-a", [batch(1, 2.)].into())
            .unwrap();
        db.save_purchase_batch("site-a", [batch(1, 9.), batch(2, 4.)].into())
            .unwrap();
        db.save_purchase_batch("site-b", [batch(1, 5.)].into())
            .unwrap();
        drop(db);
        let db = Inventory::open(&path).unwrap();
        let drafts = db.purchase_drafts().unwrap();
        assert_eq!(drafts.len(), 3);
        let draft = drafts
            .iter()
            .find(|d| d.site == "site-a" && d.supplier == 1)
            .unwrap();
        assert_eq!(draft.lines[0].quantity, 2.);
        db.purchase_transition(&draft.id, "draft", "discarded", "")
            .unwrap();
        assert!(db
            .purchase_transition(&draft.id, "draft", "sending", "")
            .is_err());
        drop(db);
        assert!(Inventory::open(&path)
            .unwrap()
            .purchase_drafts()
            .unwrap()
            .iter()
            .any(|d| d.id == draft.id && d.status == "discarded"));
    }
}
