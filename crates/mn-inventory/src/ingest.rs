//! Receiving: distributor packing slips (CSV) and bag barcodes (§3.15.4).
//!
//! Barcodes arrive as text, from a USB/Bluetooth scanner (keyboard wedge) or
//! the camera decoder. Two formats:
//! - ISO/IEC 15434 DataMatrix used by DigiKey, Mouser and others:
//!   `[)>␞06␝P<cust pn>␝1P<mfr pn>␝Q<qty>␝1T<lot>␝10D<date>␝K<po>␞␄`;
//!   scanners that cannot send control characters often render them as
//!   `<GS>`, `^]` or `{GS}`, which are accepted too;
//! - the LCSC QR payload `{pbn:...,on:...,pc:C2040,pm:STM32F103C8T6,qty:100,...}`.

use crate::db::{Inventory, LotInput, PartInput};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Receipt {
    pub distributor: Option<String>,
    pub distributor_pn: Option<String>,
    pub mpn: Option<String>,
    pub manufacturer: Option<String>,
    pub description: Option<String>,
    pub package: Option<String>,
    pub quantity: f64,
    pub unit_cost: Option<f64>,
    pub lot_code: Option<String>,
    pub date_code: Option<String>,
    pub order_id: Option<String>,
    /// Customer reference / your part number, used as the SKU when it exists.
    pub customer_ref: Option<String>,
}

fn num(s: &str) -> Option<f64> {
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    t.parse().ok()
}

fn clean(s: Option<&str>) -> Option<String> {
    s.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Parse a packing slip or order export. The distributor is detected from the headers.
pub fn parse_packing_slip(text: &str) -> Result<Vec<Receipt>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut rdr = csv::ReaderBuilder::new().flexible(true).trim(csv::Trim::All).from_reader(text.as_bytes());
    let headers: Vec<String> = rdr.headers().map_err(|e| e.to_string())?.iter().map(|h| h.to_lowercase()).collect();
    let find = |names: &[&str]| headers.iter().position(|h| names.iter().any(|n| h == n));
    let has = |n: &str| headers.iter().any(|h| h == n);
    let digikey = headers.iter().any(|h| h.contains("digi-key") || h.contains("digikey")) || (has("part number") && has("manufacturer part number") && has("customer reference"));
    let distributor = if digikey {
        "DigiKey"
    } else if headers.iter().any(|h| h.starts_with("mouser")) {
        "Mouser"
    } else if headers.iter().any(|h| h.starts_with("lcsc")) {
        "LCSC"
    } else {
        "Generic"
    };
    let dpn = find(&["digi-key part number", if digikey { "part number" } else { "\0" }, "digikey part number", "mouser no", "mouser #", "lcsc part number", "lcsc part #", "supplier part number"]);
    let mpn = find(&["manufacturer part number", "mfr. no", "mfr part number", "mfr. #", "manufacture part number", "mpn"]);
    let mfr = find(&["manufacturer", "mfr."]);
    let desc = find(&["description", "desc.", "product description"]);
    let pkg = find(&["package", "package / case"]);
    let qty = find(&["quantity shipped", "quantity", "qty.", "order qty.", "qty", "shipped qty"]).ok_or("no quantity column found")?;
    let price = find(&["unit price", "unit price($)", "unit price (usd)", "price (usd)", "unit price usd"]);
    let cref = find(&["customer reference", "customer #", "customer no", "cust. part number", "customer part number"]);
    let order = find(&["sales order", "order number", "order no", "web order number"]);
    if dpn.is_none() && mpn.is_none() {
        return Err("no part number column found (expected a distributor or manufacturer part number)".into());
    }
    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = rec.map_err(|e| e.to_string())?;
        let get = |c: Option<usize>| clean(c.and_then(|c| rec.get(c)));
        let Some(q) = get(Some(qty)).and_then(|q| num(&q)) else { continue };
        if q <= 0.0 || (get(dpn).is_none() && get(mpn).is_none()) {
            continue; // totals and blank rows
        }
        out.push(Receipt {
            distributor: Some(distributor.into()),
            distributor_pn: get(dpn),
            mpn: get(mpn),
            manufacturer: get(mfr),
            description: get(desc),
            package: get(pkg),
            quantity: q,
            unit_cost: get(price).and_then(|p| num(&p)),
            lot_code: None,
            date_code: None,
            order_id: get(order),
            customer_ref: get(cref),
        });
    }
    if out.is_empty() {
        return Err("no part rows found".into());
    }
    Ok(out)
}

/// Decode the text of a distributor bag barcode. `None` when it is not a known format.
pub fn parse_barcode(raw: &str) -> Option<Receipt> {
    let t = raw.trim();
    if t.starts_with('{') && t.contains("pc:") {
        return parse_lcsc(t);
    }
    let s = t.replace("<GS>", "\u{1d}").replace("{GS}", "\u{1d}").replace("^]", "\u{1d}").replace("<RS>", "\u{1e}").replace("{RS}", "\u{1e}").replace("<EOT>", "\u{4}");
    let body = s.strip_prefix("[)>")?;
    let body = body.trim_start_matches('\u{1e}');
    let body = body.strip_prefix("06")?;
    let mut r = Receipt::default();
    for field in body.split('\u{1d}').map(|f| f.trim_end_matches(['\u{1e}', '\u{4}'])) {
        let Some((di, v)) = split_di(field) else { continue };
        let v = v.trim();
        match di {
            "P" => r.customer_ref = clean(Some(v)),
            "1P" => r.mpn = clean(Some(v)),
            "30P" => r.distributor_pn = clean(Some(v)),
            "Q" => r.quantity = num(v).unwrap_or(0.0),
            "1T" => r.lot_code = clean(Some(v)),
            "9D" | "10D" => r.date_code = clean(Some(v)),
            "K" => r.order_id = clean(Some(v)),
            "1K" | "11K" if r.order_id.is_none() => r.order_id = clean(Some(v)),
            _ => {}
        }
    }
    // DigiKey puts its own part number in P and the MPN in 1P; Mouser puts your part number in P.
    if r.distributor_pn.is_some() {
        r.distributor = Some("DigiKey".into());
    } else if r.customer_ref.as_deref().is_some_and(|p| p.ends_with("-ND")) {
        r.distributor = Some("DigiKey".into());
        r.distributor_pn = r.customer_ref.take();
    }
    (r.quantity > 0.0 && (r.mpn.is_some() || r.distributor_pn.is_some())).then_some(r)
}

/// Data identifier: optional digits followed by one letter.
fn split_di(field: &str) -> Option<(&str, &str)> {
    let n = field.find(|c: char| c.is_ascii_alphabetic())?;
    if !field[..n].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(field.split_at(n + 1))
}

fn parse_lcsc(t: &str) -> Option<Receipt> {
    let inner = t.trim_start_matches('{').trim_end_matches('}');
    let mut r = Receipt { distributor: Some("LCSC".into()), ..Default::default() };
    for kv in inner.split(',') {
        let (k, v) = kv.split_once(':')?;
        let v = v.trim();
        match k.trim() {
            "pc" => r.distributor_pn = clean(Some(v)),
            "pm" => r.mpn = clean(Some(v)),
            "qty" => r.quantity = num(v)?,
            "on" => r.order_id = clean(Some(v)),
            "pbn" => r.lot_code = clean(Some(v)),
            _ => {}
        }
    }
    (r.quantity > 0.0 && r.distributor_pn.is_some()).then_some(r)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Received {
    pub sku: String,
    pub lot_id: i64,
    pub quantity: f64,
    pub created_part: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReceiveReport {
    pub received: Vec<Received>,
    /// Lines with no matching part (when `create_missing` is false).
    pub unmatched: Vec<Receipt>,
}

impl Inventory {
    /// Match a receipt to a part: customer reference as SKU, then MPN, then distributor PN as SKU.
    pub fn match_receipt(&self, r: &Receipt) -> crate::Result<Option<crate::Part>> {
        if let Some(c) = &r.customer_ref {
            if let Some(p) = self.find_part(c)? {
                return Ok(Some(p));
            }
        }
        if let Some(m) = &r.mpn {
            if let Some(p) = self.find_by_mpn(m)? {
                return Ok(Some(p));
            }
        }
        if let Some(d) = &r.distributor_pn {
            if let Some(p) = self.find_part(d)? {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }

    /// Check receipts in as lots at `location`. Unknown parts are created
    /// (SKU = MPN, category "Uncategorized") when `create_missing`.
    pub fn receive_all(&mut self, receipts: &[Receipt], location: Option<&str>, create_missing: bool) -> crate::Result<ReceiveReport> {
        let mut report = ReceiveReport { received: vec![], unmatched: vec![] };
        for r in receipts {
            let (part, created) = match self.match_receipt(r)? {
                Some(p) => (p, false),
                None if create_missing => {
                    let sku = r.mpn.clone().or_else(|| r.distributor_pn.clone()).unwrap_or_default().replace(['(', ')'], "");
                    let p = self.upsert_part(&PartInput {
                        sku: sku.clone(),
                        mpn: r.mpn.clone(),
                        manufacturer: r.manufacturer.clone(),
                        name: r.description.clone().map(|d| d.chars().take(80).collect()).unwrap_or_else(|| sku.clone()),
                        category: "Uncategorized".into(),
                        package: r.package.clone(),
                        description: r.description.clone(),
                        unit_cost: r.unit_cost,
                        ..Default::default()
                    })?;
                    (p, true)
                }
                None => {
                    report.unmatched.push(r.clone());
                    continue;
                }
            };
            let lot = self.receive(
                &LotInput {
                    sku: part.sku.clone(),
                    quantity: r.quantity,
                    location: location.map(str::to_string),
                    unit_cost: r.unit_cost,
                    lot_code: r.lot_code.clone(),
                    date_code: r.date_code.clone(),
                    distributor: r.distributor.clone(),
                    order_id: r.order_id.clone(),
                    ..Default::default()
                },
                &format!("received{}", r.distributor.as_deref().map(|d| format!(" ({d})")).unwrap_or_default()),
            )?;
            report.received.push(Received { sku: part.sku, lot_id: lot.id, quantity: r.quantity, created_part: created });
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{inv, part};

    const DIGIKEY: &str = "Index,Quantity,Part Number,Manufacturer Part Number,Description,Customer Reference,Backorder,Unit Price,Extended Price\n\
1,10,296-1395-5-ND,NE555P,IC OSC SGL TIMER 100KHZ 8-DIP,,0,0.42000,4.20\n\
2,100,311-10.0KHRCT-ND,RC0603FR-0710KL,RES 10K OHM 1% 1/10W 0603,R-10K-0603,0,0.01000,1.00\n\
,,,,,,,Subtotal,5.20\n";
    const MOUSER: &str = "Mouser No,Mfr. No,Manufacturer,Desc.,Order Qty.,Price (USD),Ext.: (USD)\n\
595-NE555P,NE555P,Texas Instruments,Timers,5,$0.45,$2.25\n";
    const LCSC: &str = "LCSC Part Number,Manufacture Part Number,Manufacturer,Customer NO.,Package,Description,RoHS,Order Qty.,Min\\Mult Order Qty.,Unit Price($),Order Price($)\n\
C8734,STM32F103C8T6,ST,,LQFP-48,ARM MCU,YES,5,1\\1,2.1765,10.88\n";

    #[test]
    fn packing_slips() {
        let d = parse_packing_slip(DIGIKEY).unwrap();
        assert_eq!(d.len(), 2, "the subtotal row is skipped");
        assert_eq!(d[0].distributor.as_deref(), Some("DigiKey"));
        assert_eq!((d[0].mpn.as_deref(), d[0].quantity, d[0].unit_cost), (Some("NE555P"), 10.0, Some(0.42)));
        assert_eq!(d[1].customer_ref.as_deref(), Some("R-10K-0603"));
        let m = parse_packing_slip(MOUSER).unwrap();
        assert_eq!((m[0].distributor.as_deref(), m[0].distributor_pn.as_deref(), m[0].unit_cost), (Some("Mouser"), Some("595-NE555P"), Some(0.45)));
        let l = parse_packing_slip(LCSC).unwrap();
        assert_eq!((l[0].distributor.as_deref(), l[0].mpn.as_deref(), l[0].package.as_deref(), l[0].quantity), (Some("LCSC"), Some("STM32F103C8T6"), Some("LQFP-48"), 5.0));
        assert!(parse_packing_slip("a,b\n1,2\n").is_err());
    }

    #[test]
    fn barcodes() {
        let dk = "[)>\u{1e}06\u{1d}P296-1395-5-ND\u{1d}1PNE555P\u{1d}30P296-1395-5-ND\u{1d}K12345\u{1d}1K67890\u{1d}10K1\u{1d}9D2423\u{1d}1TLOT42\u{1d}11K1\u{1d}4LTH\u{1d}Q10\u{1d}11ZPICK\u{1e}\u{4}";
        let r = parse_barcode(dk).unwrap();
        assert_eq!((r.mpn.as_deref(), r.quantity, r.lot_code.as_deref(), r.date_code.as_deref(), r.order_id.as_deref()), (Some("NE555P"), 10.0, Some("LOT42"), Some("2423"), Some("12345")));
        assert_eq!(r.distributor.as_deref(), Some("DigiKey"));
        let wedge = "[)>06<GS>PR-10K-0603<GS>1PRC0603FR-0710KL<GS>Q100<GS>KPO-7";
        let r = parse_barcode(wedge).unwrap();
        assert_eq!((r.customer_ref.as_deref(), r.mpn.as_deref(), r.quantity), (Some("R-10K-0603"), Some("RC0603FR-0710KL"), 100.0));
        let lcsc = "{pbn:PICK2401,on:WM2401,pc:C8734,pm:STM32F103C8T6,qty:5,mc:,cc:1,pdi:1,hp:0}";
        let r = parse_barcode(lcsc).unwrap();
        assert_eq!((r.distributor_pn.as_deref(), r.mpn.as_deref(), r.quantity), (Some("C8734"), Some("STM32F103C8T6"), 5.0));
        assert!(parse_barcode("hello").is_none());
        assert!(parse_barcode("[)>06<GS>1PX").is_none(), "no quantity");
    }

    #[test]
    fn receiving_matches_and_creates() {
        let (mut inv, _) = inv();
        let mut r = part("R-10K-0603", "Resistor", Some("10k"), Some("0603"));
        r.mpn = Some("RC0603FR-0710KL".into());
        inv.upsert_part(&r).unwrap();
        let slip = parse_packing_slip(DIGIKEY).unwrap();
        let rep = inv.receive_all(&slip, Some("Inbox"), false).unwrap();
        assert_eq!(rep.received.len(), 1);
        assert_eq!(rep.unmatched.len(), 1);
        let rep = inv.receive_all(&rep.unmatched.clone(), Some("Inbox"), true).unwrap();
        assert!(rep.received[0].created_part);
        assert_eq!(inv.part("NE555P").unwrap().category, "Uncategorized");
        assert_eq!(inv.stock("NE555P").unwrap().on_hand, 10.0);
        let lot = inv.lots("NE555P").unwrap().remove(0);
        assert_eq!((lot.distributor.as_deref(), lot.unit_cost, lot.location.as_deref()), (Some("DigiKey"), Some(0.42), Some("Inbox")));
        // A scanned bag of a known MPN lands on the same part.
        let scan = parse_barcode("[)>06<GS>1PRC0603FR-0710KL<GS>Q50").unwrap();
        inv.receive_all(&[scan], None, false).unwrap();
        assert_eq!(inv.stock("R-10K-0603").unwrap().on_hand, 150.0);
    }
}
