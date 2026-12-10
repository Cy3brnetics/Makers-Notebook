//! `cad_change`: find the parameter → set it → render check → bounding-box
//! comparison against what the request asked for.

use serde_json::{json, Value};

use super::{read_all, step, write_change_opts, Finish, Job};
use crate::kernel::{Halt, Kernel, SolveOpts};
use crate::objective::Inputs;
use crate::run::{Event, Phase, StopReason};
use crate::rubric;
use crate::strategy::{self, Strategy};
use crate::tools::Cap;
use crate::util::clip;

/// A top-level numeric `name = value;` assignment.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub value: f64,
    pub comment: String,
}

pub fn parse_params(text: &str) -> Vec<Param> {
    let re = regex::Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(-?\d+(?:\.\d+)?)\s*;\s*(?://\s*(.*))?$").expect("static regex");
    text.lines().filter_map(|l| re.captures(l.trim_end())).map(|c| Param { name: c[1].to_string(), value: c[2].parse().unwrap_or(0.0), comment: c.get(3).map_or("", |m| m.as_str()).trim().to_string() }).collect()
}

fn set_param(text: &str, name: &str, value: f64) -> String {
    let re = regex::Regex::new(&format!(r"(?m)^({}\s*=\s*)-?\d+(?:\.\d+)?(\s*;)", regex::escape(name))).expect("escaped regex");
    re.replace(text, |c: &regex::Captures| format!("{}{}{}", &c[1], fmt_num(value), &c[2])).into_owned()
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e12 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// (renders, bbox size, text) from the CAD check tool: the app's
/// `cad_check` JSON (`ok`, `errors`, `bounding_box_mm.size`) or text with
/// `bbox`/`size` and three numbers.
pub fn parse_render(ok: bool, output: &str) -> (bool, Option<[f64; 3]>) {
    if let Ok(v) = serde_json::from_str::<Value>(output) {
        let errs = match v.get("errors") {
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Number(n)) => n.as_u64().unwrap_or(0) > 0,
            _ => false,
        };
        let good = ok && v.get("ok").and_then(Value::as_bool).unwrap_or(true) && !errs;
        let size = v.pointer("/bounding_box_mm/size").and_then(Value::as_array).and_then(|a| {
            let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            (n.len() == 3).then(|| [n[0], n[1], n[2]])
        });
        return (good, size);
    }
    let re = regex::Regex::new(r"(?i)(?:bbox|size)[^\d-]*(-?\d+(?:\.\d+)?)[,\sx×]+(-?\d+(?:\.\d+)?)[,\sx×]+(-?\d+(?:\.\d+)?)").expect("static regex");
    let size = re.captures(output).map(|c| [c[1].parse().unwrap_or(0.0), c[2].parse().unwrap_or(0.0), c[3].parse().unwrap_or(0.0)]);
    let good = ok && !output.to_uppercase().contains("ERROR");
    (good, size)
}

const GROW: &[&str] = &["wider", "longer", "taller", "bigger", "larger", "increase", "thicker", "higher", "deeper", "enlarge", "grow", "more"];
const SHRINK: &[&str] = &["narrower", "shorter", "smaller", "decrease", "thinner", "lower", "shrink", "reduce", "less"];

/// Does the bbox change match the request's direction?
pub fn bbox_matches(request: &str, before: Option<[f64; 3]>, after: Option<[f64; 3]>) -> Result<String, String> {
    let (Some(b), Some(a)) = (before, after) else { return Ok("no bounding box to compare".into()) };
    let d: Vec<f64> = (0..3).map(|i| a[i] - b[i]).collect();
    let text = format!("{:.1}x{:.1}x{:.1} -> {:.1}x{:.1}x{:.1} mm", b[0], b[1], b[2], a[0], a[1], a[2]);
    if d.iter().all(|x| x.abs() < 1e-6) {
        return Err(format!("the bounding box did not change ({text}); that parameter may not control what was asked"));
    }
    let lower = request.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();
    if words.iter().any(|w| GROW.contains(w)) && !d.iter().any(|x| *x > 1e-6) {
        return Err(format!("the request asks for bigger but nothing grew ({text})"));
    }
    if words.iter().any(|w| SHRINK.contains(w)) && !d.iter().any(|x| *x < -1e-6) {
        return Err(format!("the request asks for smaller but nothing shrank ({text})"));
    }
    Ok(text)
}

fn render(k: &mut Kernel<'_>, path: &str) -> Result<(bool, Option<[f64; 3]>, String), Halt> {
    let out = k.tool(Cap::CadCheck, &[("path", Value::String(path.to_string()))])?;
    let (ok, size) = parse_render(out.ok, &out.output);
    let summary = match (ok, size) {
        (true, Some(s)) => format!("renders; bbox {:.1}x{:.1}x{:.1} mm", s[0], s[1], s[2]),
        (true, None) => "renders".into(),
        (false, _) => clip(&out.output, 160),
    };
    k.emit(Event::CheckResult { name: "cad_check".into(), passed: ok, errors: usize::from(!ok), summary });
    Ok((ok, size, out.output))
}

fn apply_value(k: &mut Kernel<'_>, path: &str, text: &str, name: &str, value: f64, record: bool) -> Result<Result<String, String>, Halt> {
    let new_text = set_param(text, name, value);
    if k.map.has(Cap::CadSet) {
        let out = k.tool(Cap::CadSet, &[("path", Value::String(path.into())), ("name", Value::String(name.into())), ("value", json!(value))])?;
        if !out.ok {
            return Ok(Err(out.output));
        }
        if record {
            k.note_file(path, &new_text)?;
        }
        if !k.out.files_changed.iter().any(|f| f == path) {
            k.out.files_changed.push(path.to_string());
        }
        return Ok(Ok(new_text));
    }
    Ok(write_change_opts(k, path, text, &new_text, record)?.map(|_| new_text))
}

pub(super) fn run(k: &mut Kernel<'_>, job: &Job, path: &str, request: &str) -> Result<Finish, Halt> {
    k.enter(Phase::Observe);
    let Some(original) = read_all(k, path)? else {
        return Err(Halt::stop(StopReason::MissingTool, format!("cannot read {path}")));
    };
    let params = parse_params(&original);
    if params.is_empty() {
        let q = format!("{path} has no numeric top-level parameters (`name = 10;`). Which part should change?");
        k.out.questions.push(q.clone());
        return Ok(Finish::ask(q));
    }
    k.enter(Phase::Check);
    let (ok0, b0, out0) = render(k, path)?;
    if !ok0 {
        return Err(Halt::stop(StopReason::CheckFailed, format!("{path} does not render before the change: {}", clip(&out0, 200))));
    }
    let mut corrections = String::new();
    if k.uses(|s| matches!(s, Strategy::RubberDuck)) {
        if let Some(c) = strategy::rubber_duck(k, request)? {
            corrections = c;
        }
    }
    let mut computed = String::new();
    if k.uses(|s| matches!(s, Strategy::StepwiseMath)) && rubric::has_arithmetic(request) {
        if let Some(c) = strategy::stepwise_math(k, request, "")? {
            computed = c;
        }
    }
    let mut feedback: Vec<String> = Vec::new();
    let mut text = original.clone();
    for attempt in 0..2 {
        k.enter(Phase::Act);
        let options: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let context: Vec<String> = params.iter().map(|p| format!("{} = {}{}", p.name, fmt_num(p.value), if p.comment.is_empty() { String::new() } else { format!("  // {}", p.comment) })).collect();
        let pick_in = Inputs::new().with("goal", format!("{request}{}", if corrections.is_empty() { String::new() } else { format!("\n{corrections}") })).with("options", options.join("\n")).with("context", context.join("\n"));
        let pick = k.solve(&step(job, "pick_parameter"), &pick_in, &SolveOpts { strategy: "cad".into(), feedback: feedback.clone(), ..Default::default() })?;
        let name = pick.as_str().unwrap_or("").to_string();
        let current = params.iter().find(|p| p.name == name).map(|p| p.value).unwrap_or(0.0);
        let val_in = Inputs::new().with("request", request).with("parameter", &name).with("current", fmt_num(current)).with("computed", &computed).with("context", context.join("\n"));
        let v = k.solve(&step(job, "value"), &val_in, &SolveOpts { strategy: "cad".into(), feedback: feedback.clone(), ..Default::default() })?;
        let value = v.get("value").and_then(Value::as_f64).unwrap_or(current);
        if (value - current).abs() < 1e-9 {
            feedback.push(format!("{name} is already {}; the value must change", fmt_num(current)));
            continue;
        }
        let new_text = match apply_value(k, path, &text, &name, value, true)? {
            Ok(t) => t,
            Err(e) => {
                feedback.push(format!("setting {name} failed: {}", clip(&e, 160)));
                continue;
            }
        };
        k.enter(Phase::Check);
        let (ok1, b1, out1) = render(k, path)?;
        let verdict = if ok1 { bbox_matches(request, b0, b1) } else { Err(format!("the model no longer renders: {}", clip(&out1, 160))) };
        match verdict {
            Ok(change) => {
                k.out.data = json!({"parameter": name, "from": current, "to": value, "bbox_before": b0, "bbox_after": b1});
                let s = format!("{name}: {} -> {}; bbox {change}", fmt_num(current), fmt_num(value));
                k.out.answer = Some(s.clone());
                return Ok(Finish::done(s));
            }
            Err(why) => {
                k.enter(Phase::Reflect);
                k.decide(format!("attempt {}: {why}; reverting {name}", attempt + 1));
                match apply_value(k, path, &new_text, &name, current, false)? {
                    Ok(t) => text = t,
                    Err(e) => return Err(Halt::stop(StopReason::CheckFailed, format!("{why}; and reverting failed: {e}"))),
                }
                feedback.push(format!("Setting {name} to {} was checked and rejected: {why}", fmt_num(value)));
            }
        }
    }
    Err(Halt::stop(StopReason::ContractNotMet, format!("no parameter change produced the requested result: {}", feedback.join("; "))))
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn params_and_bbox() {
        let p = parse_params("width = 60; // outer width\nheight=20;\n  inner = 3;\nmodule box() {}\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].comment, "outer width");
        assert_eq!(set_param("width = 60; // w\n", "width", 80.0), "width = 80; // w\n");
        assert!(bbox_matches("make it wider", Some([60.0, 40.0, 20.0]), Some([80.0, 40.0, 20.0])).is_ok());
        assert!(bbox_matches("make it wider", Some([60.0, 40.0, 20.0]), Some([60.0, 40.0, 20.0])).is_err());
        assert!(bbox_matches("make it smaller", Some([60.0, 40.0, 20.0]), Some([70.0, 40.0, 20.0])).is_err());
        let (ok, s) = parse_render(true, r#"{"ok":true,"errors":[],"bounding_box_mm":{"min":[0,0,0],"max":[1,2,3],"size":[1,2,3]}}"#);
        assert!(ok);
        assert_eq!(s, Some([1.0, 2.0, 3.0]));
    }
}
