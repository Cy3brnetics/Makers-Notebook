//! PartKeepr (§3.15.10): import a PartKeepr parts export (CSV, as written by
//! its grid "Export" or a database query). Columns are matched by name,
//! case-insensitively, with common aliases. A direct MySQL import is not
//! supported: export to CSV first.

use mn_inventory::PartInput;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub part: PartInput,
    pub quantity: f64,
    pub location: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Parsed {
    pub rows: Vec<Row>,
    /// (line, problem)
    pub skipped: Vec<(usize, String)>,
}

fn col(headers: &[String], names: &[&str]) -> Option<usize> {
    headers.iter().position(|h| names.iter().any(|n| h == n))
}

/// Map a PartKeepr category path to this stockroom's categories.
pub fn category(pk: &str) -> String {
    let l = pk.to_lowercase();
    let last = l.rsplit(['/', '➤', '>']).next().unwrap_or(&l).trim().to_string();
    for (k, v) in [("resistor", "resistor"), ("capacitor", "capacitor"), ("inductor", "inductor"), ("diode", "diode"), ("led", "led"), ("transistor", "transistor"), ("mosfet", "transistor"), ("crystal", "crystal"), ("connector", "connector"), ("screw", "fastener"), ("nut", "fastener"), ("fuse", "fuse"), ("ic", "ic"), ("microcontroller", "ic")] {
        if l.contains(k) {
            return v.into();
        }
    }
    if last.is_empty() {
        "misc".into()
    } else {
        last
    }
}

pub fn parse(csv_text: &str) -> Result<Parsed, String> {
    let mut rd = csv::ReaderBuilder::new().flexible(true).trim(csv::Trim::All).from_reader(csv_text.as_bytes());
    let headers: Vec<String> = rd.headers().map_err(|e| format!("not a CSV file: {e}"))?.iter().map(|h| h.to_lowercase().replace(['_', '-'], " ")).collect();
    let name = col(&headers, &["name", "part name", "part"]).ok_or("the CSV has no Name column")?;
    let desc = col(&headers, &["description", "comment"]);
    let cat = col(&headers, &["category", "category path", "categorypath"]);
    let fp = col(&headers, &["footprint", "package"]);
    let stock = col(&headers, &["stock level", "stocklevel", "stock", "quantity", "qty"]);
    let min = col(&headers, &["minimum stock", "min stock", "minstocklevel", "minimum stock level"]);
    let loc = col(&headers, &["storage location", "storagelocation", "location"]);
    let mfr = col(&headers, &["manufacturer"]);
    let mpn = col(&headers, &["manufacturer part number", "mpn", "part number"]);
    let ipn = col(&headers, &["internal part number", "ipn", "internalpartnumber", "sku"]);
    let price = col(&headers, &["average price", "price", "averageprice"]);
    let mut out = Parsed { rows: Vec::new(), skipped: Vec::new() };
    for (i, rec) in rd.records().enumerate() {
        let line = i + 2;
        let Ok(r) = rec else {
            out.skipped.push((line, "unreadable row".into()));
            continue;
        };
        let get = |c: Option<usize>| c.and_then(|c| r.get(c)).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let Some(n) = get(Some(name)) else {
            out.skipped.push((line, "no name".into()));
            continue;
        };
        let num = |c: Option<usize>| get(c).and_then(|s| s.replace(',', ".").parse::<f64>().ok());
        let sku = get(ipn).or_else(|| get(mpn)).unwrap_or_else(|| n.clone());
        out.rows.push(Row {
            part: PartInput {
                sku,
                mpn: get(mpn),
                manufacturer: get(mfr),
                name: n,
                category: get(cat).map(|c| category(&c)).unwrap_or_else(|| "misc".into()),
                package: get(fp),
                description: get(desc),
                unit_cost: num(price),
                min_stock: num(min),
                ..Default::default()
            },
            quantity: num(stock).unwrap_or(0.0).max(0.0),
            location: get(loc).map(|l| l.replace(" ➤ ", "/").replace(" > ", "/")),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_partkeepr_export() {
        let csv = "Name,Description,Category,Footprint,Stock Level,Minimum Stock,Storage Location,Manufacturer,Manufacturer Part Number,Average Price\n\
ATmega328P-AU,8-bit MCU,Root Category ➤ ICs ➤ Microcontrollers,TQFP-32,12,2,Cabinet ➤ Drawer 3,Microchip,ATMEGA328P-AU,\"2,10\"\n\
10k,Resistor 1%,Resistors,0603,4000,500,Cabinet ➤ Drawer 1,,,0.002\n\
,missing name,,,,,,,,\n";
        let p = parse(csv).unwrap();
        assert_eq!(p.rows.len(), 2);
        assert_eq!(p.skipped, vec![(4, "no name".into())]);
        let a = &p.rows[0];
        assert_eq!((a.part.sku.as_str(), a.part.category.as_str(), a.quantity, a.location.as_deref(), a.part.unit_cost), ("ATMEGA328P-AU", "ic", 12.0, Some("Cabinet/Drawer 3"), Some(2.10)));
        assert_eq!((p.rows[1].part.sku.as_str(), p.rows[1].part.category.as_str(), p.rows[1].part.min_stock), ("10k", "resistor", Some(500.0)));
        assert!(parse("Foo,Bar\n1,2\n").unwrap_err().contains("Name"));
    }
}
