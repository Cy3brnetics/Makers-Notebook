//! JSON helpers: the canonical, diff-friendly printer used for flow files
//! and generated snapshots, value truncation for debugger records, and
//! text conversion for templates.

use serde_json::{Map, Number, Value};

/// Lines longer than this are broken up.
pub const LINE: usize = 120;

/// Keys that come first, in this order; the rest follow alphabetically.
const KEY_ORDER: &[&str] = &[
    "schema_version", "id", "name", "type", "title", "label", "description", "about", "capabilities", "limits", "triggers", "nodes", "edges", "subflows", "params", "position", "disabled",
    "from", "to",
];

fn rank(k: &str) -> (usize, &str) {
    (KEY_ORDER.iter().position(|x| *x == k).unwrap_or(KEY_ORDER.len()), k)
}

/// Flow, node, edge and sub-flow objects get the fixed key order; everything
/// else (params, payloads) stays alphabetical.
fn structural(m: &Map<String, Value>) -> bool {
    m.contains_key("schema_version") || (m.contains_key("id") && (m.contains_key("type") || m.contains_key("nodes"))) || (m.contains_key("from") && m.contains_key("to") && m.len() == 2)
}

fn ordered(m: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut v: Vec<(&String, &Value)> = m.iter().collect();
    if structural(m) {
        v.sort_by(|a, b| rank(a.0).cmp(&rank(b.0)));
    }
    v
}

fn string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The value on one line: `{ "a": 1, "b": [1, 2] }`.
pub fn one_line(v: &Value) -> String {
    match v {
        Value::Object(m) if m.is_empty() => "{}".into(),
        Value::Object(m) => format!("{{ {} }}", ordered(m).iter().map(|(k, v)| format!("{}: {}", string(k), one_line(v))).collect::<Vec<_>>().join(", ")),
        Value::Array(a) if a.is_empty() => "[]".into(),
        Value::Array(a) => format!("[{}]", a.iter().map(one_line).collect::<Vec<_>>().join(", ")),
        Value::String(s) => string(s),
        other => other.to_string(),
    }
}

fn write(out: &mut String, v: &Value, indent: usize, prefix: usize, depth: usize) {
    let always_open = depth == 0 || (depth == 1 && matches!(v, Value::Array(a) if a.iter().any(Value::is_object)));
    let line = one_line(v);
    if !always_open && indent + prefix + line.len() <= LINE {
        out.push_str(&line);
        return;
    }
    let pad = " ".repeat(indent + 2);
    match v {
        Value::Object(m) if !m.is_empty() => {
            out.push_str("{\n");
            let items = ordered(m);
            for (i, (k, val)) in items.iter().enumerate() {
                let key = format!("{}: ", string(k));
                out.push_str(&pad);
                out.push_str(&key);
                write(out, val, indent + 2, key.len(), depth + 1);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&" ".repeat(indent));
            out.push('}');
        }
        Value::Array(a) if !a.is_empty() => {
            out.push_str("[\n");
            for (i, val) in a.iter().enumerate() {
                out.push_str(&pad);
                write(out, val, indent + 2, 0, depth + 1);
                out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
            }
            out.push_str(&" ".repeat(indent));
            out.push(']');
        }
        _ => out.push_str(&line),
    }
}

/// Canonical pretty JSON: known keys first, short containers on one line,
/// arrays of objects at the top level one item per line, trailing newline.
pub fn pretty(v: &Value) -> String {
    let mut out = String::new();
    write(&mut out, v, 0, 0, 0);
    out.push('\n');
    out
}

/// A number as people write it: `8`, `0.5`, `20` (not `20.0`).
pub fn fmt_number(n: &Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    fmt_f64(f)
}

pub fn fmt_f64(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

/// Text for templates and notifications: strings as-is, `null` empty,
/// numbers without a needless `.0`, containers as compact JSON.
pub fn to_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => fmt_number(n),
        other => other.to_string(),
    }
}

/// Limits for values kept in debugger records (wire samples, outputs).
#[derive(Debug, Clone, Copy)]
pub struct Cut {
    pub max_str: usize,
    pub max_items: usize,
    pub max_depth: usize,
    /// Total JSON bytes after cutting; tightened until it fits.
    pub max_bytes: usize,
}

impl Default for Cut {
    fn default() -> Self {
        Cut { max_str: 2000, max_items: 50, max_depth: 8, max_bytes: 4000 }
    }
}

fn cut_at(v: &Value, c: &Cut, depth: usize, cut: &mut bool) -> Value {
    match v {
        Value::String(s) if s.chars().count() > c.max_str => {
            *cut = true;
            let n = s.chars().count();
            format!("{}… [{} more chars]", s.chars().take(c.max_str).collect::<String>(), n - c.max_str).into()
        }
        Value::Array(_) | Value::Object(_) if depth >= c.max_depth => {
            *cut = true;
            Value::String("…".into())
        }
        Value::Array(a) => {
            let mut out: Vec<Value> = a.iter().take(c.max_items).map(|x| cut_at(x, c, depth + 1, cut)).collect();
            if a.len() > c.max_items {
                *cut = true;
                out.push(Value::String(format!("… {} more items", a.len() - c.max_items)));
            }
            Value::Array(out)
        }
        Value::Object(m) => {
            let mut out = Map::new();
            for (i, (k, x)) in m.iter().enumerate() {
                if i >= c.max_items {
                    *cut = true;
                    out.insert("…".into(), Value::String(format!("{} more keys", m.len() - c.max_items)));
                    break;
                }
                out.insert(k.clone(), cut_at(x, c, depth + 1, cut));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Cut a value for a debugger record. Returns the value and whether anything was cut.
pub fn cut(v: &Value, c: Cut) -> (Value, bool) {
    let mut c = c;
    for _ in 0..4 {
        let mut was = false;
        let out = cut_at(v, &c, 0, &mut was);
        if out.to_string().len() <= c.max_bytes {
            return (out, was);
        }
        c.max_str = (c.max_str / 3).max(40);
        c.max_items = (c.max_items / 2).max(5);
        c.max_depth = (c.max_depth / 2).max(2);
    }
    let text = v.to_string();
    let keep: String = text.chars().take(c.max_bytes.saturating_sub(64)).collect();
    (Value::String(format!("{keep}… [cut]")), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pretty_is_compact_where_it_fits() {
        let v = json!({ "b": [1, 2], "id": "x", "nodes": [{ "id": "a", "type": "t" }], "schema_version": 1 });
        assert_eq!(pretty(&v), "{\n  \"schema_version\": 1,\n  \"id\": \"x\",\n  \"nodes\": [\n    { \"id\": \"a\", \"type\": \"t\" }\n  ],\n  \"b\": [1, 2]\n}\n");
    }

    #[test]
    fn numbers_and_text() {
        assert_eq!(to_text(&json!(20.0)), "20");
        assert_eq!(to_text(&json!(0.5)), "0.5");
        assert_eq!(to_text(&json!(null)), "");
        assert_eq!(to_text(&json!({ "a": 1 })), "{\"a\":1}");
    }

    #[test]
    fn cutting() {
        let (v, was) = cut(&json!({ "s": "x".repeat(5000) }), Cut::default());
        assert!(was && v.to_string().len() < 4000);
        let (v, was) = cut(&json!([1, 2, 3]), Cut::default());
        assert!(!was && v == json!([1, 2, 3]));
    }
}
