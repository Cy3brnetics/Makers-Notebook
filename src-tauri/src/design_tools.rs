//! AI design tools (docs/cad-design.md §5): hard-coded ops on a BLADE design
//! (`*.design.json`) over `mn-design`. A model picks an op and its numbers;
//! it never writes geometry. Each write updates the design and its generated
//! `.scad` together, through the same plan/apply path as the other file
//! tools (approval prompt with the diff, local history, provenance signing),
//! and every object an agent adds is tagged `origin: "ai"` with its id.
//!
//! A child module of `aitools`, so it shares the path rules and plans.

use super::*;
use mn_design::doc::{BoolOp, Origin as DOrigin};
use mn_design::{presets, Design, Object, Source as DSource, Value as DValue};

const PRIMS: &[&str] = &["cube", "sphere", "cylinder", "cone", "torus"];

fn design_path(ctx: &Ctx, a: &Value) -> R<(String, PathBuf)> {
    let (norm, full, _) = resolve(ctx, need(a, "path")?)?;
    if !norm.to_ascii_lowercase().ends_with(".design.json") {
        return Err(bad("path", "must be a .design.json file (for example cad/robot.design.json)"));
    }
    Ok((norm, full))
}

/// The other write rules stay (no .maker, VCS folders or user deny rules); only
/// the raw-design rule is lifted, since these tools record origins.
fn design_writable(ctx: &Ctx, norm: &str) -> R<()> {
    let lower = norm.to_ascii_lowercase();
    if lower.split('/').any(|c| NO_WRITE_PARTS.contains(&c)) || under(norm, ".maker") || ctx.controls.denies_write(norm) {
        return Err(refuse(write_refusal(&ctx.controls, norm).unwrap_or_else(|| format!("{norm} is not writable"))));
    }
    if let Some(dir) = &ctx.engine_dir {
        mn_engine::integrity::check_agent_write(&mn_engine::EngineDir::new(dir.clone()), &ctx.root.join(norm)).map_err(refuse)?;
    }
    Ok(())
}

fn load_design(norm: &str, full: &Path) -> R<(Option<Existing>, Design)> {
    match load(norm, full)? {
        Some(e) => {
            let d = Design::parse(&e.text).map_err(|m| fail(format!("{norm}: {m}")))?;
            Ok((Some(e), d))
        }
        None => {
            let name = norm.rsplit('/').next().unwrap_or(norm).trim_end_matches(".design.json").to_string();
            Ok((None, Design::new(&name)))
        }
    }
}

/// Who an object is tagged with: a person through the tools stays manual; any agent is AI.
fn origin(ctx: &Ctx) -> (DOrigin, Option<String>) {
    match &ctx.agent {
        Some((agent, _)) if agent.starts_with("human/") => (DOrigin::Manual, Some(agent.trim_start_matches("human/").to_string())),
        Some((agent, model)) => (DOrigin::Ai, Some(if model.is_empty() { agent.clone() } else { format!("{agent} ({model})") })),
        None => (DOrigin::Ai, None),
    }
}

fn vec3(a: &Value, k: &str) -> R<Option<[f64; 3]>> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(v)) if v.len() == 3 => {
            let mut out = [0.0; 3];
            for (i, x) in v.iter().enumerate() {
                out[i] = x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())).filter(|f: &f64| f.is_finite()).ok_or_else(|| bad(k, "must be three numbers [x, y, z]"))?;
            }
            Ok(Some(out))
        }
        _ => Err(bad(k, "must be three numbers [x, y, z]")),
    }
}

fn number(a: &Value, k: &str, d: f64) -> R<f64> {
    Ok(num(a, k)?.unwrap_or(d))
}

fn ids(a: &Value) -> R<Vec<String>> {
    if let Some(v) = a.get("ids").and_then(Value::as_array) {
        let out: Vec<String> = v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
        if !out.is_empty() {
            return Ok(out);
        }
    }
    if let Some(id) = s(a, "id") {
        return Ok(vec![id.to_string()]);
    }
    Err(bad("ids", "give the object ids (from design_read)"))
}

fn dvalue(v: &Value) -> R<DValue> {
    Ok(match v {
        Value::Bool(b) => DValue::Bool(*b),
        Value::Number(n) => DValue::Num(n.as_f64().unwrap_or(0.0)),
        Value::String(t) => t.trim().parse::<f64>().map(DValue::Num).unwrap_or_else(|_| DValue::Str(t.clone())),
        Value::Array(xs) => DValue::List(xs.iter().map(|x| x.as_f64().ok_or_else(|| bad("value", "lists hold numbers only"))).collect::<R<_>>()?),
        _ => return Err(bad("value", "a number, true/false, a string or a list of numbers")),
    })
}

fn color(a: &Value) -> R<Option<String>> {
    match s(a, "color") {
        None => Ok(None),
        Some(c) => {
            let c = c.trim().to_ascii_lowercase();
            if c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit()) {
                Ok(Some(c))
            } else {
                Err(bad("color", "a #rrggbb colour such as #8fb8c9"))
            }
        }
    }
}

/// Load, change, and plan both files (design + generated .scad).
fn plan_change(ctx: &Ctx, a: &Value, f: impl FnOnce(&mut Design) -> R<(String, Value)>) -> R<Vec<Plan>> {
    let (path, full) = design_path(ctx, a)?;
    design_writable(ctx, &path)?;
    let (old, mut d) = load_design(&path, &full)?;
    let (what, extra) = f(&mut d)?;
    d.validate().map_err(fail)?;
    let scad_rel = mn_design::scad_path_for(&path).ok_or_else(|| bad("path", "must end in .design.json"))?;
    let (scad_norm, scad_full) = writable(ctx, &scad_rel)?;
    let scad_old = load(&scad_norm, &scad_full)?;
    if let Some(o) = &scad_old {
        if !mn_design::is_generated(&o.text) {
            return Err(refuse(format!("{scad_norm} exists and was not generated by BLADE design; rename it or pick another design path, so it is not overwritten")));
        }
    }
    let json_plan = Plan { path: path.clone(), full, old, new: d.to_text(), what: what.clone(), extra };
    let scad_plan = Plan { path: scad_norm.clone(), full: scad_full, old: scad_old, new: mn_design::compile(&d), what: format!("Regenerate {scad_norm} from {path}"), extra: json!({}) };
    Ok(vec![json_plan, scad_plan])
}

fn apply_all(ctx: &Ctx, plans: Vec<Plan>) -> R {
    let mut files = Vec::new();
    let mut extra = Value::Null;
    for (i, p) in plans.into_iter().enumerate() {
        if i == 0 {
            extra = p.extra.clone();
        }
        let r = apply(ctx, p)?;
        files.push(json!({ "path": r["path"], "changed": r["changed"], "added": r.get("added"), "removed": r.get("removed") }));
    }
    let mut out = json!({ "files": files, "next": "design_read shows the result; the user sees it live in the Design workspace (Ctrl+Alt+D)." });
    if let (Value::Object(o), Value::Object(e)) = (&mut out, extra) {
        o.extend(e);
    }
    Ok(out)
}

fn describe_plans(r: R<Vec<Plan>>, name: &str) -> Option<String> {
    Some(match r {
        Ok(ps) => ps.iter().map(Plan::describe).collect::<Vec<_>>().join("\n\n"),
        Err(e) => format!("{name}: this call will fail and change nothing ({e})"),
    })
}

macro_rules! design_tool {
    ($run:ident, $desc:ident, $plan:ident, $name:literal) => {
        fn $run(ctx: &Ctx, a: &Value) -> R {
            $plan(ctx, a).and_then(|p| apply_all(ctx, p))
        }
        fn $desc(ctx: &Ctx, a: &Value) -> Option<String> {
            describe_plans($plan(ctx, a), $name)
        }
    };
}

// ---------------------------------------------------------------- read

fn design_read(ctx: &Ctx, a: &Value) -> R {
    let (path, full) = design_path(ctx, a)?;
    let (old, d) = load_design(&path, &full)?;
    let objects: Vec<Value> = d
        .objects
        .iter()
        .map(|o| {
            let kind = match &o.source {
                DSource::Library { name, call, .. } => format!("part {name}: {}", clip(call, 120)),
                DSource::Primitive { shape, params } => format!("{shape} {}", serde_json::to_string(params).unwrap_or_default()),
                DSource::File { path, call, .. } => format!("file {path}{}", call.as_ref().map(|c| format!(": {c}")).unwrap_or_default()),
                DSource::Group { op } => format!("group{}", op.map(|o| format!(" ({})", o.as_str())).unwrap_or_default()),
            };
            let mut v = json!({ "id": o.id, "what": kind, "position": o.transform.position, "rotation": o.transform.rotation, "origin": if o.origin == DOrigin::Ai { "ai" } else { "manual" } });
            if let Some(n) = &o.name {
                v["name"] = json!(n);
            }
            if let Some(p) = &o.parent {
                v["parent"] = json!(p);
            }
            if o.transform.scale != [1.0, 1.0, 1.0] {
                v["scale"] = json!(o.transform.scale);
            }
            if let Some(c) = &o.color {
                v["color"] = json!(c);
            }
            if o.locks.is_some() {
                v["locks"] = json!(o.locks);
            }
            if o.bounds.is_some() {
                let b = d.world_bounds(&o.id);
                v["size"] = json!([r4(b.max[0] - b.min[0]), r4(b.max[1] - b.min[1]), r4(b.max[2] - b.min[2])]);
            }
            v
        })
        .collect();
    Ok(json!({
        "path": path,
        "exists": old.is_some(),
        "name": d.name,
        "objects": objects,
        "joints": d.joints,
        "animation": d.animation.as_ref().map(|an| json!({ "duration": an.duration, "tracks": an.tracks.len(), "camera_keys": an.camera.as_ref().map(|c| c.len()).unwrap_or(0), "couplings": an.couplings })),
        "presets": presets::PRESETS,
        "primitives": PRIMS,
        "scad": mn_design::scad_path_for(&path),
    }))
}

// ---------------------------------------------------------------- add

fn placed(ctx: &Ctx, a: &Value, source: DSource) -> R<Object> {
    let mut o = Object::new("", source);
    let (org, by) = origin(ctx);
    o.origin = org;
    o.by = by;
    if let Some(p) = vec3(a, "position")? {
        o.transform.position = p;
    }
    if let Some(r) = vec3(a, "rotation")? {
        o.transform.rotation = r;
    }
    if let Some(sc) = vec3(a, "scale")? {
        o.transform.scale = sc;
    }
    o.color = color(a)?;
    o.name = s(a, "label").map(|x| clip(x, 80));
    o.parent = s(a, "parent").map(str::to_string);
    Ok(o)
}

fn plan_add_part(ctx: &Ctx, a: &Value) -> R<Vec<Plan>> {
    let source = if let Some(file) = s(a, "file") {
        DSource::File { path: file.trim().to_string(), call: s(a, "call").map(str::to_string), params: Default::default() }
    } else {
        let includes: Vec<String> = a.get("includes").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        for i in &includes {
            let t = i.trim();
            if !(t.starts_with("include <") || t.starts_with("use <")) || !t.ends_with('>') {
                return Err(bad("includes", format!("each line is `include <lib/file.scad>` or `use <lib/file.scad>` (got \"{}\")", clip(t, 80))));
            }
        }
        let call = need(a, "call")?.trim().to_string();
        if !call.contains('(') {
            return Err(bad("call", "a module call such as cuboid([20,10,5], rounding=1)"));
        }
        DSource::Library { lib: s(a, "lib").map(str::to_string), name: s(a, "name").map(str::to_string).unwrap_or_else(|| call.split('(').next().unwrap_or("part").trim().to_string()), includes, call }
    };
    let o = placed(ctx, a, source)?;
    plan_change(ctx, a, move |d| {
        if let Some(p) = &o.parent {
            if !matches!(d.get(p).map(|x| &x.source), Some(DSource::Group { .. })) {
                return Err(bad("parent", format!("{p} is not a group in this design")));
            }
        }
        let id = d.add(o);
        Ok((format!("Add part {id} to the design"), json!({ "id": id })))
    })
}

fn plan_add_primitive(ctx: &Ctx, a: &Value) -> R<Vec<Plan>> {
    let shape = need(a, "shape")?;
    if !PRIMS.contains(&shape) {
        return Err(bad("shape", format!("one of {}", PRIMS.join(", "))));
    }
    let mut params = std::collections::BTreeMap::new();
    if let Some(p) = a.get("params").and_then(Value::as_object) {
        for (k, v) in p {
            params.insert(k.clone(), dvalue(v)?);
        }
    }
    let o = placed(ctx, a, DSource::Primitive { shape: shape.to_string(), params })?;
    plan_change(ctx, a, move |d| {
        let id = d.add(o);
        Ok((format!("Add a {shape} ({id}) to the design"), json!({ "id": id })))
    })
}

// ---------------------------------------------------------------- move

fn plan_move(ctx: &Ctx, a: &Value) -> R<Vec<Plan>> {
    let targets = ids(a)?;
    let (pos, rot, sc, by, rby) = (vec3(a, "position")?, vec3(a, "rotation")?, vec3(a, "scale")?, vec3(a, "move_by")?, vec3(a, "rotate_by")?);
    if pos.is_none() && rot.is_none() && sc.is_none() && by.is_none() && rby.is_none() {
        return Err(bad("position", "give position, rotation, scale, move_by or rotate_by"));
    }
    plan_change(ctx, a, move |d| {
        let mut skipped = Vec::new();
        for id in &targets {
            let o = d.get(id).ok_or_else(|| bad("ids", format!("no object {id}; design_read lists them")))?;
            let t = o.transform.clone();
            let p = by.map(|b| [t.position[0] + b[0], t.position[1] + b[1], t.position[2] + b[2]]).or(pos);
            let r = rby.map(|b| [t.rotation[0] + b[0], t.rotation[1] + b[1], t.rotation[2] + b[2]]).or(rot);
            for why in d.set_transform(id, p, r, sc).map_err(fail)? {
                skipped.push(format!("{id}: {why}"));
            }
        }
        Ok((format!("Move/rotate/scale {}", targets.join(", ")), json!({ "ids": targets, "skipped": skipped })))
    })
}

// ---------------------------------------------------------------- arrange

const ARRANGE_OPS: &[&str] = &["align", "distribute", "array_linear", "array_polar", "group", "union", "difference", "intersection", "delete"];

fn plan_arrange(ctx: &Ctx, a: &Value) -> R<Vec<Plan>> {
    let op = need(a, "op")?.to_string();
    if !ARRANGE_OPS.contains(&op.as_str()) {
        return Err(bad("op", format!("one of {}", ARRANGE_OPS.join(", "))));
    }
    let targets = ids(a)?;
    let axis = s(a, "axis").unwrap_or("x").to_string();
    let mode = s(a, "mode").unwrap_or("min").to_string();
    let count = count(a, "count", 2, 500)?;
    let step = vec3(a, "step")?;
    let center = vec3(a, "center")?;
    let angle = number(a, "angle", 360.0)?;
    let name = s(a, "label").map(str::to_string);
    let (org, _) = origin(ctx);
    plan_change(ctx, a, move |d| {
        let ax = || mn_design::ops::axis_index(&axis).map_err(|e| bad("axis", e));
        let first = targets[0].clone();
        let out = match op.as_str() {
            "align" => {
                d.align(&targets, ax()?, &mode).map_err(|e| bad("mode", e))?;
                json!({ "aligned": targets })
            }
            "distribute" => {
                d.distribute(&targets, ax()?).map_err(fail)?;
                json!({ "distributed": targets })
            }
            "array_linear" => json!({ "new_ids": d.array_linear(&first, count, step.ok_or_else(|| bad("step", "the offset between copies, e.g. [20, 0, 0]"))?).map_err(fail)? }),
            "array_polar" => {
                let c = center.unwrap_or([0.0; 3]);
                let axis_v = match ax()? {
                    0 => [1.0, 0.0, 0.0],
                    1 => [0.0, 1.0, 0.0],
                    _ => [0.0, 0.0, 1.0],
                };
                json!({ "new_ids": d.array_polar(&first, count, c, axis_v, angle).map_err(fail)? })
            }
            "group" | "union" | "difference" | "intersection" => {
                let bop = match op.as_str() {
                    "union" => Some(BoolOp::Union),
                    "difference" => Some(BoolOp::Difference),
                    "intersection" => Some(BoolOp::Intersection),
                    _ => None,
                };
                json!({ "id": d.group(&targets, name, bop, org).map_err(fail)? })
            }
            _ => {
                let gone = d.remove(&targets);
                let kept: Vec<&String> = targets.iter().filter(|t| !gone.contains(t)).collect();
                json!({ "deleted": gone, "kept_locked": kept })
            }
        };
        Ok((format!("{op} {}", targets.join(", ")), out))
    })
}

// ---------------------------------------------------------------- params

fn plan_set_param(ctx: &Ctx, a: &Value) -> R<Vec<Plan>> {
    let id = need(a, "id")?.to_string();
    let name = s(a, "name").map(str::to_string);
    let value = a.get("value").map(dvalue).transpose()?;
    let col = color(a)?;
    let label = s(a, "label").map(|x| clip(x, 80));
    let hidden = a.get("hidden").and_then(Value::as_bool);
    if name.is_none() && col.is_none() && label.is_none() && hidden.is_none() {
        return Err(bad("name", "give name + value, color, label or hidden"));
    }
    plan_change(ctx, a, move |d| {
        d.get(&id).ok_or_else(|| bad("id", format!("no object {id}; design_read lists them")))?;
        let mut done = Vec::new();
        if let Some(n) = &name {
            let v = value.ok_or_else(|| bad("value", "is required with name"))?;
            done.push(d.set_param(&id, n, v).map_err(fail)?);
        }
        let o = d.get_mut(&id).unwrap();
        if let Some(c) = col {
            o.color = Some(c.clone());
            done.push(format!("color {c}"));
        }
        if let Some(l) = label {
            o.name = Some(l.clone());
            done.push(format!("label {l}"));
        }
        if let Some(h) = hidden {
            o.hidden = h;
            done.push(format!("hidden {h}"));
        }
        Ok((format!("Change {id}: {}", done.join("; ")), json!({ "id": id, "changed": done })))
    })
}

// ---------------------------------------------------------------- animate

fn plan_animate(ctx: &Ctx, a: &Value) -> R<Vec<Plan>> {
    let preset = need(a, "preset")?.to_string();
    if !presets::PRESETS.contains(&preset.as_str()) {
        return Err(bad("preset", format!("one of {}", presets::PRESETS.join(", "))));
    }
    let id = s(a, "id").map(str::to_string);
    let list = ids(a).unwrap_or_default();
    let driven = s(a, "driven").map(str::to_string);
    let axis = vec3(a, "axis")?;
    let pivot = vec3(a, "pivot")?;
    let turns = number(a, "turns", 1.0)?;
    let dur = number(a, "duration", 4.0)?.clamp(0.1, 600.0);
    let distance = number(a, "distance", 20.0)?;
    let angle = number(a, "angle", 90.0)?;
    let pitch = number(a, "pitch", 2.0)?;
    let ratio = num(a, "ratio")?;
    let factor = number(a, "factor", 1.0)?;
    let mode = s(a, "mode").unwrap_or("both").to_string();
    plan_change(ctx, a, move |d| {
        let one = || id.clone().ok_or_else(|| bad("id", format!("{preset} needs the object id")));
        let out = match preset.as_str() {
            "explode" => json!({ "parts": presets::explode(d, &list, factor, dur, &mode).map_err(fail)? }),
            "turntable" => {
                presets::turntable(d, dur, turns);
                json!({ "camera": "orbit" })
            }
            "rotate" => json!({ "joint": presets::rotate(d, &one()?, axis.unwrap_or([0., 0., 1.]), pivot, turns, dur).map_err(fail)? }),
            "slide" => json!({ "joint": presets::slide(d, &one()?, axis.unwrap_or([1., 0., 0.]), distance, dur).map_err(fail)? }),
            "gear_pair" => {
                let (ja, jb, r) = presets::gear_pair(d, &one()?, &driven.clone().ok_or_else(|| bad("driven", "the second gear's id"))?, ratio, turns, dur, axis.unwrap_or([0., 0., 1.])).map_err(fail)?;
                json!({ "joints": [ja, jb], "ratio": r })
            }
            "belt_drive" => {
                let (ja, jb) = presets::belt_drive(d, &one()?, &driven.clone().ok_or_else(|| bad("driven", "the carriage's id"))?, pitch, axis.unwrap_or([1., 0., 0.]), turns, dur).map_err(fail)?;
                json!({ "joints": [ja, jb] })
            }
            _ => json!({ "joint": presets::hinge(d, &one()?, pivot, axis.unwrap_or([1., 0., 0.]), angle, dur).map_err(fail)? }),
        };
        Ok((format!("Add the {preset} motion preset"), out))
    })
}

design_tool!(run_add_part, describe_add_part, plan_add_part, "design_add_part");
design_tool!(run_add_primitive, describe_add_primitive, plan_add_primitive, "design_add_primitive");
design_tool!(run_move, describe_move_t, plan_move, "design_move");
design_tool!(run_arrange, describe_arrange, plan_arrange, "design_arrange");
design_tool!(run_set_param, describe_set_param, plan_set_param, "design_set_param");
design_tool!(run_animate, describe_animate, plan_animate, "design_animate");

fn p_vec(what: &str) -> Value {
    json!({ "type": "array", "items": { "type": ["number", "string"] }, "minItems": 3, "maxItems": 3, "description": what })
}

/// The design tools, appended to the catalog.
pub fn defs() -> Vec<Def> {
    let path = || p_path("a .design.json file (created if missing; its .scad is regenerated beside it)");
    let ids_p = || json!({ "type": "array", "items": { "type": "string" }, "maxItems": 200, "description": "Object ids from design_read" });
    vec![
        Def {
            name: "design_read",
            group: "cad",
            description: "Read a BLADE design (*.design.json): objects with ids, what they are, position, rotation, size, origin (manual/ai), groups, joints and the animation. Start here before changing a design.",
            schema: obj(&["path"], json!({ "path": path() })),
            run: Run::Read(design_read),
        },
        Def {
            name: "design_add_part",
            group: "cad",
            description: "Add a library part to a design: give `includes` and `call` exactly as library_find_part returns them (or `file` + optional `call` for a project .scad, relative to the design's folder). Optional position/rotation [x,y,z] (mm, degrees), color #rrggbb, label, parent group id.",
            schema: obj(&["path"], json!({
                "path": path(), "lib": p_str("Library folder, e.g. BOSL2"), "name": p_str("Part name"),
                "includes": { "type": "array", "items": { "type": "string" }, "maxItems": 20, "description": "Lines like include <BOSL2/std.scad>" },
                "call": p_str("The module call, e.g. cuboid([20,10,5], rounding=1)"), "file": p_str("A .scad file relative to the design's folder"),
                "position": p_vec("[x, y, z] mm"), "rotation": p_vec("[x, y, z] degrees"), "scale": p_vec("[x, y, z]"), "color": p_str("#rrggbb"), "label": p_str("Display name"), "parent": p_str("Group id"),
            })),
            run: Run::Act(run_add_part, describe_add_part),
        },
        Def {
            name: "design_add_primitive",
            group: "cad",
            description: "Add a primitive to a design: shape cube (params size [x,y,z], center), sphere (r), cylinder (h, r or r1/r2, center), cone (h, r1, r2) or torus (R, r). Optional position/rotation/scale [x,y,z], color, label, parent.",
            schema: obj(&["path", "shape"], json!({
                "path": path(), "shape": { "type": "string", "enum": PRIMS }, "params": { "type": "object", "description": "e.g. {\"size\": [20, 10, 5]}" },
                "position": p_vec("[x, y, z] mm"), "rotation": p_vec("[x, y, z] degrees"), "scale": p_vec("[x, y, z]"), "color": p_str("#rrggbb"), "label": p_str("Display name"), "parent": p_str("Group id"),
            })),
            run: Run::Act(run_add_primitive, describe_add_primitive),
        },
        Def {
            name: "design_move",
            group: "cad",
            description: "Move, rotate or scale objects in a design. Absolute: position / rotation / scale [x,y,z]. Relative: move_by / rotate_by. Locked objects are skipped and reported.",
            schema: obj(&["path"], json!({
                "path": path(), "id": p_str("One object id"), "ids": ids_p(),
                "position": p_vec("[x, y, z] mm"), "rotation": p_vec("[x, y, z] degrees"), "scale": p_vec("[x, y, z]"), "move_by": p_vec("[dx, dy, dz] mm"), "rotate_by": p_vec("[dx, dy, dz] degrees"),
            })),
            run: Run::Act(run_move, describe_move_t),
        },
        Def {
            name: "design_arrange",
            group: "cad",
            description: "Arrange objects: op align (axis x|y|z, mode min|center|max), distribute (axis, 3+ ids), array_linear (count, step [x,y,z]), array_polar (count, center, axis, angle), group, union, difference (first id is the base), intersection, delete.",
            schema: obj(&["path", "op"], json!({
                "path": path(), "op": { "type": "string", "enum": ARRANGE_OPS }, "id": p_str("One object id"), "ids": ids_p(),
                "axis": { "type": "string", "enum": ["x", "y", "z"] }, "mode": { "type": "string", "enum": ["min", "center", "max"] },
                "count": p_int("Copies including the original"), "step": p_vec("Offset between copies [x, y, z]"), "center": p_vec("Polar centre [x, y, z]"), "angle": p_num("Polar sweep in degrees (360 = full circle)"), "label": p_str("Group name"),
            })),
            run: Run::Act(run_arrange, describe_arrange),
        },
        Def {
            name: "design_set_param",
            group: "cad",
            description: "Change an object: a parameter (name + value; primitive params or a named argument of the part's call, e.g. length=12), and/or color #rrggbb, label, hidden.",
            schema: obj(&["path", "id"], json!({
                "path": path(), "id": p_str("Object id"), "name": p_str("Parameter name"), "value": { "description": "Number, true/false, string or list of numbers" },
                "color": p_str("#rrggbb"), "label": p_str("Display name"), "hidden": p_bool("Hide (kept as % background, never printed)"),
            })),
            run: Run::Act(run_set_param, describe_set_param),
        },
        Def {
            name: "design_animate",
            group: "cad",
            description: "Add a motion preset to a design's timeline: explode (ids, factor, mode explode|assemble|both), turntable, rotate (id, axis, pivot, turns), slide (id, axis, distance), gear_pair (id = driver, driven; ratio from tooth counts), belt_drive (id = screw, driven = carriage, pitch mm/turn), hinge (id, pivot, axis, angle).",
            schema: obj(&["path", "preset"], json!({
                "path": path(), "preset": { "type": "string", "enum": presets::PRESETS }, "id": p_str("The moving (or driving) object"), "ids": ids_p(), "driven": p_str("Second object for gear_pair / belt_drive"),
                "axis": p_vec("Axis direction [x, y, z]"), "pivot": p_vec("A point on the axis [x, y, z]"), "turns": p_num("Turns over the duration"), "duration": p_num("Seconds"),
                "distance": p_num("Slide travel mm"), "angle": p_num("Hinge angle degrees"), "pitch": p_num("mm of travel per turn"), "ratio": p_num("Gear ratio override"), "factor": p_num("Explode distance factor"),
                "mode": { "type": "string", "enum": ["explode", "assemble", "both"] },
            })),
            run: Run::Act(run_animate, describe_animate),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> (tempfile::TempDir, Ctx) {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Ctx::new(dir.path(), Policy::default());
        c.agent = Some(("local/qwen3.5-9b".into(), "qwen3.5-9b".into()));
        (dir, c)
    }

    fn run(c: &Ctx, name: &str, a: Value) -> R {
        match defs().into_iter().find(|d| d.name == name).unwrap().run {
            Run::Read(f) | Run::Act(f, _) => f(c, &a),
            Run::Edit(p) => p(c, &a).and_then(|p| apply(c, p)),
        }
    }

    #[test]
    fn defs_are_well_formed() {
        for d in defs() {
            assert!(d.schema["type"] == "object" && d.schema["additionalProperties"] == false, "{}", d.name);
            assert!(d.description.len() > 40 && d.description.len() < 900, "{}", d.name);
            assert_eq!(d.group, "cad");
        }
        let names: Vec<&str> = defs().iter().map(|d| d.name).collect();
        assert!(catalog().iter().all(|d| !names.contains(&d.name)), "no clash with the catalog");
    }

    #[test]
    fn ops_write_the_design_and_its_scad_tagged_ai() {
        let (dir, c) = ctx();
        let p = "cad/bot.design.json";
        let r = run(&c, "design_add_primitive", json!({ "path": p, "shape": "cube", "params": { "size": [20, 10, 2] }, "color": "#8FB8C9" })).unwrap();
        assert_eq!(r["id"], "o1");
        run(&c, "design_add_part", json!({ "path": p, "includes": ["include <BOSL2/std.scad>"], "call": "cuboid([5,5,5])", "position": [0, 0, 2] })).unwrap();
        run(&c, "design_arrange", json!({ "path": p, "op": "array_linear", "id": "o2", "count": 3, "step": [10, 0, 0] })).unwrap();
        run(&c, "design_move", json!({ "path": p, "id": "o1", "move_by": [1, 0, 0] })).unwrap();
        run(&c, "design_set_param", json!({ "path": p, "id": "o2", "name": "rounding", "value": 1 })).unwrap();
        run(&c, "design_animate", json!({ "path": p, "preset": "rotate", "id": "o2", "turns": 2 })).unwrap();
        let d = Design::parse(&std::fs::read_to_string(dir.path().join(p)).unwrap()).unwrap();
        assert_eq!(d.objects.len(), 4);
        assert!(d.objects.iter().all(|o| o.origin == DOrigin::Ai && o.by.as_deref() == Some("local/qwen3.5-9b (qwen3.5-9b)")));
        assert_eq!(d.objects[0].color.as_deref(), Some("#8fb8c9"));
        assert_eq!(d.objects[0].transform.position, [1.0, 0.0, 0.0]);
        let scad = std::fs::read_to_string(dir.path().join("cad/bot.scad")).unwrap();
        assert!(mn_design::is_generated(&scad));
        assert_eq!(scad, mn_design::compile(&d));
        assert!(scad.contains("cuboid([5,5,5], rounding=1);"), "{scad}");
        let read = run(&c, "design_read", json!({ "path": p })).unwrap();
        assert_eq!(read["objects"].as_array().unwrap().len(), 4);
        assert_eq!(read["joints"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn refuses_bad_input_and_hand_written_scad() {
        let (dir, c) = ctx();
        assert!(matches!(run(&c, "design_add_primitive", json!({ "path": "a.json", "shape": "cube" })), Err(ToolError::InvalidArgs(_))));
        assert!(run(&c, "design_add_primitive", json!({ "path": "a.design.json", "shape": "pyramid" })).is_err());
        assert!(run(&c, "design_add_part", json!({ "path": "a.design.json", "includes": ["rm -rf /"], "call": "x()" })).is_err());
        assert!(run(&c, "design_add_primitive", json!({ "path": ".maker/x.design.json", "shape": "cube" })).is_err());
        std::fs::write(dir.path().join("b.scad"), "cube(1); // mine\n").unwrap();
        let e = run(&c, "design_add_primitive", json!({ "path": "b.design.json", "shape": "cube" })).unwrap_err();
        assert!(format!("{e:?}").contains("not generated"), "{e:?}");
        assert!(!dir.path().join("b.design.json").exists());
        // Origins can't be forged by writing the design as text.
        let raw = catalog().into_iter().find(|d| d.name == "write_file").unwrap();
        if let Run::Edit(plan) = raw.run {
            assert!(matches!(plan(&c, &json!({ "path": "x.design.json", "content": "{}" })), Err(ToolError::Refused(_))));
        }
        // A person calling through the tools stays manual.
        let mut h = Ctx::new(dir.path(), Policy::default());
        h.agent = Some(("human/gabe".into(), String::new()));
        run(&h, "design_add_primitive", json!({ "path": "c.design.json", "shape": "sphere" })).unwrap();
        let d = Design::parse(&std::fs::read_to_string(dir.path().join("c.design.json")).unwrap()).unwrap();
        assert_eq!(d.objects[0].origin, DOrigin::Manual);
    }
}
