//! OpenSCAD Customizer parameters, parsed the way OpenSCAD's own customizer
//! reads them: top-level literal assignments before the first module or
//! function, with an optional widget comment on the same line, a
//! description comment on the line above, and `/* [Group] */` tabs.
//! The `Hidden` group is not shown.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Text(String),
    Vector(Vec<f64>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub value: Value,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Widget {
    Slider { min: f64, max: f64, step: f64 },
    Dropdown { choices: Vec<Choice> },
    Checkbox,
    Number { step: Option<f64> },
    Text { max_length: Option<usize> },
    Vector { min: Option<f64>, max: Option<f64>, step: Option<f64> },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Param {
    pub name: String,
    pub default: Value,
    pub widget: Widget,
    pub description: String,
    pub group: String,
    /// 1-based source line.
    pub line: usize,
}

fn parse_literal(s: &str) -> Option<Value> {
    let s = s.trim();
    if s == "true" {
        return Some(Value::Bool(true));
    }
    if s == "false" {
        return Some(Value::Bool(false));
    }
    if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        if !inner.contains('"') || inner.contains("\\\"") {
            return Some(Value::Text(inner.replace("\\\"", "\"").replace("\\\\", "\\")));
        }
        return None;
    }
    if let Some(inner) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        if inner.contains(':') {
            return None; // a range, not a vector literal
        }
        let v: Option<Vec<f64>> = inner.split(',').map(|x| x.trim().parse().ok()).collect();
        return v.filter(|v| !v.is_empty() && v.len() <= 4).map(Value::Vector);
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite()).map(Value::Number)
}

/// Split `a = 1; // [0:10]` into (statement, trailing comment).
fn split_comment(line: &str) -> (&str, Option<&str>) {
    let mut in_str = false;
    let b = line.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'/' if !in_str && b[i + 1] == b'/' => return (&line[..i], Some(line[i + 2..].trim())),
            _ => {}
        }
        i += 1;
    }
    (line, None)
}

fn widget_for(default: &Value, comment: Option<&str>) -> Widget {
    let spec = comment.and_then(|c| c.strip_prefix('[').and_then(|r| r.split(']').next()));
    match (default, spec) {
        (Value::Bool(_), _) => Widget::Checkbox,
        (Value::Vector(_), Some(sp)) => {
            let n: Vec<f64> = sp.split(':').filter_map(|x| x.trim().parse().ok()).collect();
            match n.as_slice() {
                [max] => Widget::Vector { min: None, max: Some(*max), step: None },
                [min, max] => Widget::Vector { min: Some(*min), max: Some(*max), step: None },
                [min, step, max] => Widget::Vector { min: Some(*min), max: Some(*max), step: Some(*step) },
                _ => Widget::Vector { min: None, max: None, step: None },
            }
        }
        (Value::Vector(_), None) => Widget::Vector { min: None, max: None, step: None },
        (_, Some(sp)) if sp.contains(',') || (!sp.contains(':') && !sp.trim().is_empty() && sp.trim().parse::<f64>().is_err()) => {
            let choices = sp
                .split(',')
                .map(|item| {
                    let item = item.trim();
                    // "10:Small" labels a value; a bare item is its own label.
                    let (v, l) = match item.split_once(':') {
                        Some((v, l)) => (v.trim(), l.trim()),
                        None => (item, item),
                    };
                    let value = match default {
                        Value::Number(_) => v.parse().map(Value::Number).unwrap_or(Value::Text(v.to_string())),
                        _ => Value::Text(v.trim_matches('"').to_string()),
                    };
                    Choice { value, label: l.trim_matches('"').to_string() }
                })
                .collect();
            Widget::Dropdown { choices }
        }
        (Value::Number(_), Some(sp)) => {
            let n: Vec<f64> = sp.split(':').filter_map(|x| x.trim().parse().ok()).collect();
            match n.as_slice() {
                [max] if !sp.contains(':') => Widget::Slider { min: 0.0, max: *max, step: 1.0 },
                [min, max] => Widget::Slider { min: *min, max: *max, step: if (max - min).abs() <= 10.0 { 0.1 } else { 1.0 } },
                [min, step, max] => Widget::Slider { min: *min, max: *max, step: *step },
                _ => Widget::Number { step: None },
            }
        }
        (Value::Number(_), None) => Widget::Number { step: None },
        (Value::Text(_), Some(sp)) => Widget::Text { max_length: sp.trim().parse().ok() },
        // OpenSCAD writes a string's maximum length as a bare number: `// 12`.
        (Value::Text(_), None) => Widget::Text { max_length: comment.and_then(|c| c.trim().parse().ok()) },
    }
}

pub fn parse(source: &str) -> Vec<Param> {
    let mut out = Vec::new();
    let mut group = String::from("Parameters");
    let mut prev_comment: Option<String> = None;
    let mut depth = 0i32; // brace depth: only top level counts
    let mut in_block_comment = false;
    for (i, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if in_block_comment {
            if line.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("/*") {
            // "/* [Group] */" sets the tab.
            if let Some(g) = rest.trim().strip_prefix('[').and_then(|r| r.split(']').next()) {
                if rest.contains("*/") {
                    group = g.trim().to_string();
                    prev_comment = None;
                    continue;
                }
            }
            if !rest.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if depth == 0 && (line.starts_with("module ") || line.starts_with("function ")) {
            break; // parameters end at the first definition
        }
        if let Some(c) = line.strip_prefix("//") {
            prev_comment = Some(c.trim().to_string());
            continue;
        }
        let (stmt, comment) = split_comment(line);
        let opens = stmt.matches('{').count() as i32;
        let closes = stmt.matches('}').count() as i32;
        if depth == 0 && group != "Hidden" {
            if let Some((name, rhs)) = stmt.split_once('=') {
                let name = name.trim();
                let rhs = rhs.trim().trim_end_matches(';').trim();
                let valid_name = !name.is_empty()
                    && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                    && !name.starts_with('$')
                    && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
                if valid_name && stmt.trim_end().ends_with(';') && !stmt.contains("==") {
                    if let Some(default) = parse_literal(rhs) {
                        out.push(Param {
                            widget: widget_for(&default, comment),
                            name: name.to_string(),
                            default,
                            description: prev_comment.take().unwrap_or_default(),
                            group: group.clone(),
                            line: i + 1,
                        });
                    }
                }
            }
        }
        depth += opens - closes;
        if !line.is_empty() {
            prev_comment = None;
        }
    }
    out
}

/// An OpenSCAD literal for `-D name=value`.
pub fn literal(v: &Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                format!("{n}")
            }
        }
        Value::Text(s) => format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
        Value::Vector(v) => format!("[{}]", v.iter().map(|x| literal(&Value::Number(*x))).collect::<Vec<_>>().join(",")),
    }
}

/// `-D` arguments for the values that differ from the defaults. Unknown
/// names are ignored so a stale UI cannot inject arbitrary definitions.
pub fn define_args(params: &[Param], values: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let mut out = Vec::new();
    for p in params {
        let Some(j) = values.get(&p.name) else { continue };
        let v: Option<Value> = match (&p.default, j) {
            (Value::Bool(_), serde_json::Value::Bool(b)) => Some(Value::Bool(*b)),
            (Value::Number(_), serde_json::Value::Number(n)) => n.as_f64().map(Value::Number),
            (Value::Number(_), serde_json::Value::String(s)) => s.parse().ok().map(Value::Number),
            (Value::Text(_), serde_json::Value::String(s)) => Some(Value::Text(s.clone())),
            (Value::Vector(_), serde_json::Value::Array(a)) => a.iter().map(|x| x.as_f64()).collect::<Option<Vec<_>>>().map(Value::Vector),
            _ => None,
        };
        if let Some(v) = v.filter(|v| *v != p.default) {
            out.push("-D".into());
            out.push(format!("{}={}", p.name, literal(&v)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
// Width of the box
width = 40; // [10:100]
height = 20; // [5:2.5:50]
wall = 1.6;
/* [Style] */
// Lid style
lid = "snap"; // [snap, slide, none]
size = 2; // [1:Small, 2:Medium, 3:Large]
rounded = true;
label = "Rover"; // 12
offset = [1, 2, 3]; // [-10:10]
/* [Hidden] */
$fn = 64;
eps = 0.01;
module box() { inner = 5; }
after = 3;
"#;

    #[test]
    fn parses_widgets_groups_and_descriptions() {
        let p = parse(SRC);
        let names: Vec<_> = p.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["width", "height", "wall", "lid", "size", "rounded", "label", "offset"]);
        assert_eq!(p[0].widget, Widget::Slider { min: 10.0, max: 100.0, step: 1.0 });
        assert_eq!(p[0].description, "Width of the box");
        assert_eq!(p[0].group, "Parameters");
        assert_eq!(p[1].widget, Widget::Slider { min: 5.0, max: 50.0, step: 2.5 });
        assert_eq!(p[2].widget, Widget::Number { step: None });
        assert_eq!(p[3].group, "Style");
        assert_eq!(p[3].description, "Lid style");
        match &p[3].widget {
            Widget::Dropdown { choices } => assert_eq!(choices.len(), 3),
            w => panic!("{w:?}"),
        }
        match &p[4].widget {
            Widget::Dropdown { choices } => {
                assert_eq!(choices[1].value, Value::Number(2.0));
                assert_eq!(choices[1].label, "Medium");
            }
            w => panic!("{w:?}"),
        }
        assert_eq!(p[5].widget, Widget::Checkbox);
        assert_eq!(p[6].widget, Widget::Text { max_length: Some(12) });
        assert_eq!(p[7].default, Value::Vector(vec![1.0, 2.0, 3.0]));
        assert_eq!(p[0].line, 3);
    }

    #[test]
    fn ignores_expressions_and_inner_scopes() {
        let p = parse("a = 2 * b;\nif (x) { c = 1; }\nd = 4;\ne = [0:5];\n");
        assert_eq!(p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["d"]);
    }

    #[test]
    fn defines_only_changed_known_values() {
        let p = parse(SRC);
        let v: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
            r#"{"width": 40, "height": 30, "lid": "slide \"x\"", "rounded": false, "offset": [0, 0.5, 1], "evil": "1; import(\"/etc/passwd\")"}"#,
        )
        .unwrap();
        let a = define_args(&p, &v);
        assert_eq!(
            a,
            vec!["-D", "height=30", "-D", "lid=\"slide \\\"x\\\"\"", "-D", "rounded=false", "-D", "offset=[0,0.5,1]"]
        );
    }
}
