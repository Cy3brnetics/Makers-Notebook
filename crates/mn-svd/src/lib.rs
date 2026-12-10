//! CMSIS-SVD (Phase 10, §3.24.2): the register map of a microcontroller.
//! Peripherals (with `derivedFrom`), registers and clusters (with `dim`
//! arrays), fields (bitOffset/bitWidth, lsb/msb or `[m:l]`), and enumerated
//! values; plus decoding a register value into its fields.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Field {
    pub name: String,
    pub description: String,
    pub lsb: u32,
    pub width: u32,
    pub access: String,
    pub values: Vec<(u64, String, String)>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Register {
    pub name: String,
    pub description: String,
    pub address: u64,
    pub size: u32,
    pub reset: u64,
    pub access: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Peripheral {
    pub name: String,
    pub description: String,
    pub base: u64,
    pub group: String,
    pub registers: Vec<Register>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Device {
    pub name: String,
    pub cpu: String,
    pub peripherals: Vec<Peripheral>,
}

fn num(s: &str) -> Option<u64> {
    let t = s.trim().replace('_', "");
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else if let Some(b) = t.strip_prefix('#') {
        u64::from_str_radix(&b.replace(['x', 'X'], "0"), 2).ok()
    } else {
        t.parse().ok()
    }
}

fn text<'a>(n: roxmltree::Node<'a, 'a>, tag: &str) -> Option<&'a str> {
    n.children().find(|c| c.has_tag_name(tag)).and_then(|c| c.text()).map(str::trim)
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Defaults {
    size: u32,
    reset: u64,
    access: String,
}

fn defaults(n: roxmltree::Node, up: &Defaults) -> Defaults {
    Defaults {
        size: text(n, "size").and_then(num).map(|v| v as u32).unwrap_or(up.size),
        reset: text(n, "resetValue").and_then(num).unwrap_or(up.reset),
        access: text(n, "access").map(str::to_string).unwrap_or(up.access.clone()),
    }
}

fn fields(r: roxmltree::Node, access: &str) -> Vec<Field> {
    let Some(fs) = r.children().find(|c| c.has_tag_name("fields")) else { return Vec::new() };
    let mut out: Vec<Field> = fs
        .children()
        .filter(|c| c.has_tag_name("field"))
        .filter_map(|f| {
            let (lsb, width) = if let (Some(o), Some(w)) = (text(f, "bitOffset").and_then(num), text(f, "bitWidth").and_then(num)) {
                (o as u32, w as u32)
            } else if let (Some(l), Some(m)) = (text(f, "lsb").and_then(num), text(f, "msb").and_then(num)) {
                // msb below lsb is malformed: skip the field (found by fuzzing).
                (l as u32, m.checked_sub(l)?.saturating_add(1) as u32)
            } else {
                let br = text(f, "bitRange")?.trim_matches(|c| c == '[' || c == ']');
                let (m, l) = br.split_once(':')?;
                let (m, l) = (num(m)?, num(l)?);
                (l as u32, m.checked_sub(l)?.saturating_add(1) as u32)
            };
            let values = f
                .children()
                .filter(|c| c.has_tag_name("enumeratedValues"))
                .flat_map(|e| e.children().filter(|c| c.has_tag_name("enumeratedValue")))
                .filter_map(|v| Some((text(v, "value").and_then(num)?, text(v, "name")?.to_string(), clean(text(v, "description").unwrap_or("")))))
                .collect();
            Some(Field { name: text(f, "name")?.to_string(), description: clean(text(f, "description").unwrap_or("")), lsb, width, access: text(f, "access").unwrap_or(access).to_string(), values })
        })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.lsb));
    out
}

/// Largest `dim` array accepted.
pub const MAX_DIM: u64 = 4096;
/// Registers kept per peripheral (nested cluster arrays multiply).
pub const MAX_REGISTERS: usize = 100_000;

/// Expand `dim` arrays: `NAME%s` with dimIndex (or 0..dim), stepping by dimIncrement.
fn dims(n: roxmltree::Node) -> Vec<(String, u64)> {
    let name = text(n, "name").unwrap_or("?").to_string();
    let Some(dim) = text(n, "dim").and_then(num) else { return vec![(name, 0)] };
    // Bounded: a hostile `<dim>4294967295</dim>` tried to allocate ~100 GB
    // (found by fuzzing). Real devices stay far below this.
    let dim = dim.min(MAX_DIM);
    let inc = text(n, "dimIncrement").and_then(num).unwrap_or(4);
    let idx: Vec<String> = match text(n, "dimIndex") {
        Some(s) if s.contains('-') && !s.contains(',') => {
            let (a, b) = s.split_once('-').unwrap();
            match (num(a), num(b)) {
                (Some(a), Some(b)) => (a..=b).take(dim as usize).map(|i| i.to_string()).collect(),
                _ => (b'A'..=b'Z').take(dim as usize).map(|c| (c as char).to_string()).collect(),
            }
        }
        Some(s) => s.split(',').map(|x| x.trim().to_string()).collect(),
        None => (0..dim).map(|i| i.to_string()).collect(),
    };
    idx.iter().take(dim as usize).enumerate().map(|(i, x)| (name.replace("[%s]", x).replace("%s", x), (i as u64).wrapping_mul(inc))).collect()
}

fn registers(n: roxmltree::Node, base: u64, prefix: &str, d: &Defaults, out: &mut Vec<Register>) {
    for c in n.children() {
        // Nested cluster arrays multiply; stop at a total cap.
        if out.len() >= MAX_REGISTERS {
            return;
        }
        if c.has_tag_name("register") {
            let dd = defaults(c, d);
            let off = text(c, "addressOffset").and_then(num).unwrap_or(0);
            let fs = fields(c, &dd.access);
            for (name, step) in dims(c) {
                out.push(Register { name: format!("{prefix}{name}"), description: clean(text(c, "description").unwrap_or("")), address: base.wrapping_add(off).wrapping_add(step), size: dd.size, reset: dd.reset, access: dd.access.clone(), fields: fs.clone() });
            }
        } else if c.has_tag_name("cluster") {
            let dd = defaults(c, d);
            let off = text(c, "addressOffset").and_then(num).unwrap_or(0);
            for (name, step) in dims(c) {
                if out.len() >= MAX_REGISTERS {
                    break;
                }
                registers(c, base.wrapping_add(off).wrapping_add(step), &format!("{prefix}{name}."), &dd, out);
            }
        }
    }
}

pub fn parse(xml: &str) -> Result<Device, String> {
    let doc = roxmltree::Document::parse_with_options(xml, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| e.to_string())?;
    let dev = doc.root_element();
    if !dev.has_tag_name("device") {
        return Err("not a CMSIS-SVD file (no <device>)".into());
    }
    let d0 = defaults(dev, &Defaults { size: 32, reset: 0, access: "read-write".into() });
    let ps = dev.children().find(|c| c.has_tag_name("peripherals")).ok_or("no <peripherals>")?;
    let nodes: Vec<_> = ps.children().filter(|c| c.has_tag_name("peripheral")).collect();
    let mut out: Vec<Peripheral> = Vec::new();
    for p in &nodes {
        let base = text(*p, "baseAddress").and_then(num).unwrap_or(0);
        let dd = defaults(*p, &d0);
        let mut regs = Vec::new();
        if let Some(r) = p.children().find(|c| c.has_tag_name("registers")) {
            registers(r, base, "", &dd, &mut regs);
        }
        let mut desc = clean(text(*p, "description").unwrap_or(""));
        let mut group = text(*p, "groupName").unwrap_or("").to_string();
        if let Some(from) = p.attribute("derivedFrom") {
            if let Some(src) = nodes.iter().find(|n| text(**n, "name") == Some(from)) {
                if regs.is_empty() {
                    let sbase = text(*src, "baseAddress").and_then(num).unwrap_or(0);
                    let sd = defaults(*src, &d0);
                    if let Some(r) = src.children().find(|c| c.has_tag_name("registers")) {
                        let mut tmp = Vec::new();
                        registers(r, sbase, "", &sd, &mut tmp);
                        regs = tmp.into_iter().map(|mut x| { x.address = x.address.wrapping_sub(sbase).wrapping_add(base); x }).collect();
                    }
                }
                if desc.is_empty() {
                    desc = clean(text(*src, "description").unwrap_or(""));
                }
                if group.is_empty() {
                    group = text(*src, "groupName").unwrap_or("").to_string();
                }
            }
        }
        out.push(Peripheral { name: text(*p, "name").unwrap_or("?").to_string(), description: desc, base, group, registers: regs });
    }
    out.sort_by_key(|p| p.base);
    Ok(Device { name: text(dev, "name").unwrap_or("?").to_string(), cpu: dev.children().find(|c| c.has_tag_name("cpu")).and_then(|c| text(c, "name")).unwrap_or("").to_string(), peripherals: out })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FieldValue {
    pub name: String,
    pub bits: String,
    pub value: u64,
    pub meaning: Option<String>,
}

/// Split a register value into its fields.
pub fn decode(r: &Register, value: u64) -> Vec<FieldValue> {
    r.fields
        .iter()
        .map(|f| {
            let mask = if f.width >= 64 { u64::MAX } else { (1u64 << f.width) - 1 };
            // checked: a file can claim lsb >= 64.
            let v = value.checked_shr(f.lsb).unwrap_or(0) & mask;
            FieldValue {
                name: f.name.clone(),
                bits: if f.width == 1 { format!("{}", f.lsb) } else { format!("{}:{}", f.lsb.saturating_add(f.width.max(1)).saturating_sub(1), f.lsb) },
                value: v,
                meaning: f.values.iter().find(|e| e.0 == v).map(|e| if e.2.is_empty() { e.1.clone() } else { format!("{} ({})", e.1, e.2) }),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVD: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<device schemaVersion="1.1">
  <name>MINI32</name>
  <cpu><name>CM4</name></cpu>
  <size>32</size><resetValue>0x00000000</resetValue>
  <peripherals>
    <peripheral>
      <name>GPIOA</name><description>General purpose I/O</description><groupName>GPIO</groupName>
      <baseAddress>0x40020000</baseAddress>
      <registers>
        <register>
          <name>MODER</name><description>GPIO port mode register</description><addressOffset>0x00</addressOffset><resetValue>0xA8000000</resetValue>
          <fields>
            <field><name>MODER1</name><bitOffset>2</bitOffset><bitWidth>2</bitWidth>
              <enumeratedValues>
                <enumeratedValue><name>Input</name><value>0</value></enumeratedValue>
                <enumeratedValue><name>Output</name><description>General purpose output</description><value>1</value></enumeratedValue>
                <enumeratedValue><name>Alternate</name><value>0b10</value></enumeratedValue>
              </enumeratedValues>
            </field>
            <field><name>MODER0</name><bitRange>[1:0]</bitRange></field>
          </fields>
        </register>
        <register>
          <dim>2</dim><dimIncrement>4</dimIncrement><dimIndex>L,H</dimIndex>
          <name>AFR%s</name><addressOffset>0x20</addressOffset>
          <fields><field><name>AFSEL0</name><lsb>0</lsb><msb>3</msb></field></fields>
        </register>
      </registers>
    </peripheral>
    <peripheral derivedFrom="GPIOA">
      <name>GPIOB</name><baseAddress>0x40020400</baseAddress>
    </peripheral>
  </peripherals>
</device>"#;

    #[test]
    fn parses_and_decodes() {
        let d = parse(SVD).unwrap();
        assert_eq!((d.name.as_str(), d.cpu.as_str(), d.peripherals.len()), ("MINI32", "CM4", 2));
        let a = &d.peripherals[0];
        assert_eq!(a.registers.iter().map(|r| (r.name.as_str(), r.address)).collect::<Vec<_>>(), [("MODER", 0x4002_0000), ("AFRL", 0x4002_0020), ("AFRH", 0x4002_0024)]);
        assert_eq!(a.registers[0].reset, 0xA800_0000);
        let b = &d.peripherals[1];
        assert_eq!(b.registers[2].address, 0x4002_0424);
        assert_eq!((b.group.as_str(), b.description.as_str()), ("GPIO", "General purpose I/O"));
        let f = decode(&a.registers[0], 0b0110);
        assert_eq!(f[0], FieldValue { name: "MODER1".into(), bits: "3:2".into(), value: 1, meaning: Some("Output (General purpose output)".into()) });
        assert_eq!((f[1].bits.as_str(), f[1].value), ("1:0", 2));
        assert_eq!(decode(&a.registers[1], 0xB)[0].value, 0xB);
        assert!(parse("<x/>").is_err());
    }
}
