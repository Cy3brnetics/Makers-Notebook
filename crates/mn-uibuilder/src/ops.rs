//! Typed operations on a design: what the editor and the AI use to change it.
//! Every op is checked against the catalog; mistakes come back with the
//! nearest valid names so a small model can correct itself.

use crate::catalog::{self, component, handler_kind, is_hex_color, px_width, style_tokens, Component};
use crate::design::{is_ident, is_route, route_params, Collection, Design, Field, Handler, Node, Page, StateVar, SLOTS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    AddNode {
        parent: String,
        #[serde(default)]
        index: Option<usize>,
        #[serde(rename = "type")]
        ty: String,
        #[serde(default)]
        props: BTreeMap<String, Value>,
        #[serde(default)]
        id: Option<String>,
    },
    RemoveNode { id: String },
    MoveNode { id: String, parent: String, #[serde(default)] index: Option<usize> },
    DuplicateNode { id: String },
    /// `value: null` resets the prop to its default.
    SetProp { id: String, prop: String, value: Value },
    /// `value: ""` removes the style key.
    SetStyle { id: String, key: String, value: String },
    /// `var: ""` removes the binding.
    Bind { id: String, prop: String, var: String },
    AddState { name: String, #[serde(rename = "type")] ty: String, #[serde(default)] default: Value },
    RemoveState { name: String },
    /// Adds, or replaces the handler with the same id.
    AddHandler { #[serde(default)] id: Option<String>, kind: String, #[serde(default)] params: BTreeMap<String, Value> },
    RemoveHandler { id: String },
    /// `handler: ""` disconnects the event.
    Connect { id: String, event: String, handler: String },
    AddPage { #[serde(default)] id: Option<String>, title: String },
    RemovePage { id: String },
    /// Change a page's title, route path, shell use, SEO description or nav visibility.
    SetPage {
        id: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        layout: Option<bool>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        hidden: Option<bool>,
    },
    /// Turn a layout slot (header | sidebar | footer) on or off; its root id is `shell_<slot>`.
    SetShell { slot: String, enabled: bool },
    /// Per-breakpoint override (sm | md | lg): direction, columns, hidden, size, width, gap. `value: ""` removes.
    SetResponsive { id: String, bp: String, key: String, value: String },
    AddCollection { name: String, #[serde(default)] label: String, #[serde(default)] fields: Vec<Field> },
    RemoveCollection { name: String },
    /// Adds a field, or replaces the field with the same name.
    AddField { collection: String, field: Field },
    RemoveField { collection: String, name: String },
    SetSeed { collection: String, records: Vec<BTreeMap<String, Value>> },
    SetTheme {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        hue: Option<u16>,
        #[serde(default)]
        accent: Option<String>,
        #[serde(default)]
        radius: Option<String>,
        #[serde(default)]
        font: Option<String>,
    },
    SetTarget { target: String },
    /// "" = no backend.
    SetBackend { backend: String },
}

/// Levenshtein distance (small inputs only).
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != *cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Up to three nearest names, best first (prefix / substring matches count as close).
pub fn nearest<'a>(word: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let w = word.to_lowercase().replace(['-', ' '], "_");
    let mut v: Vec<(usize, &str)> = names
        .into_iter()
        .map(|n| {
            let d = distance(&w, n);
            let d = if n.contains(&w) || w.contains(n) { d.min(1) } else { d };
            (d, n)
        })
        .filter(|(d, n)| *d <= (n.len().max(w.len()) / 2).max(2))
        .collect();
    v.sort();
    v.into_iter().take(3).map(|(_, n)| n.to_string()).collect()
}

fn unknown(what: &str, word: &str, names: Vec<&str>) -> String {
    let near = nearest(word, names.iter().copied());
    if near.is_empty() {
        format!("unknown {what} '{word}'; valid: {}", names.join(", "))
    } else {
        format!("unknown {what} '{word}'; did you mean {}?", near.join(" or "))
    }
}

fn comp(ty: &str) -> Result<&'static Component, String> {
    component(ty).ok_or_else(|| unknown("component type", ty, catalog::catalog().iter().map(|c| c.id.as_str()).collect()))
}

/// Check (and normalise) a prop value against its spec.
pub fn check_prop(c: &Component, prop: &str, value: &Value) -> Result<Value, String> {
    let spec = c.prop(prop).ok_or_else(|| unknown(&format!("prop of {}", c.id), prop, c.props.iter().map(|p| p.name.as_str()).collect()))?;
    let bad = |want: &str| format!("{}.{prop} must be {want}, got {value}", c.id);
    let v = match spec.kind.as_str() {
        "bool" => match value {
            Value::Bool(_) => value.clone(),
            Value::String(s) if s == "true" || s == "false" => Value::Bool(s == "true"),
            _ => return Err(bad("true or false")),
        },
        "number" | "int" => {
            let f = match value {
                Value::Number(n) => n.as_f64().unwrap_or(0.0),
                Value::String(s) => s.trim().parse::<f64>().map_err(|_| bad("a number"))?,
                _ => return Err(bad("a number")),
            };
            if !f.is_finite() {
                return Err(bad("a finite number"));
            }
            if spec.kind == "int" && f.fract() != 0.0 {
                return Err(bad("a whole number"));
            }
            if spec.min.is_some_and(|m| f < m) || spec.max.is_some_and(|m| f > m) {
                return Err(bad(&format!("between {} and {}", spec.min.unwrap_or(f64::MIN), spec.max.unwrap_or(f64::MAX))));
            }
            catalog::num(f)
        }
        "enum" | "icon" => {
            let s = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return Err(bad("one of the options")),
            };
            if !spec.options.contains(&s) {
                return Err(unknown(&format!("value for {}.{prop}", c.id), &s, spec.options.iter().map(String::as_str).collect()));
            }
            Value::String(s)
        }
        "color" => match value.as_str() {
            Some(s) if is_hex_color(s) => Value::String(s.to_lowercase()),
            _ => return Err(bad("a colour like #ff8800")),
        },
        "list" | "pages" | "fields" => match value {
            Value::Array(a) if a.iter().all(Value::is_string) => value.clone(),
            Value::String(s) => json!(catalog::split_list(s)),
            _ => return Err(bad("a list of strings")),
        },
        "page" | "collection" | "field" => match value {
            Value::String(s) if s.is_empty() || is_ident(s) => value.clone(),
            _ => return Err(bad("a lower_snake_case name")),
        },
        "records" => match value {
            Value::Array(_) => value.clone(),
            _ => return Err(bad("a list of records")),
        },
        "record" => match value {
            Value::Object(_) => value.clone(),
            _ => return Err(bad("a record object")),
        },
        _ => match value {
            Value::String(_) => value.clone(),
            Value::Number(_) | Value::Bool(_) => Value::String(value.to_string()),
            _ => return Err(bad("text")),
        },
    };
    if let Value::String(s) = &v {
        if s.len() > 4000 {
            return Err(format!("{}.{prop} is too long (max 4000 characters)", c.id));
        }
    }
    Ok(v)
}

fn check_style(key: &str, value: &str) -> Result<(), String> {
    let tokens = style_tokens(key).ok_or_else(|| unknown("style key", key, catalog::STYLE.iter().map(|(k, _)| *k).collect()))?;
    if value.is_empty() || tokens.contains(&value) || (key == "width" && px_width(value).is_some()) {
        Ok(())
    } else {
        let mut names: Vec<&str> = tokens.to_vec();
        if key == "width" {
            names.push("<16..2000>px");
        }
        Err(unknown(&format!("token for {key}"), value, names))
    }
}

fn check_state_value(ty: &str, v: &Value) -> Result<Value, String> {
    Ok(match (ty, v) {
        (_, Value::Null) => match ty {
            "bool" => json!(false),
            "string" => json!(""),
            "list" => json!([]),
            "record" => json!({}),
            _ => json!(0),
        },
        ("list", Value::Array(_)) => v.clone(),
        ("record", Value::Object(_)) => v.clone(),
        ("bool", Value::Bool(_)) => v.clone(),
        ("int", Value::Number(n)) if n.as_f64().is_some_and(|f| f.fract() == 0.0) => v.clone(),
        ("number", Value::Number(_)) => v.clone(),
        ("string", Value::String(s)) if s.len() <= 4000 => v.clone(),
        _ => return Err(format!("default {v} does not fit type {ty}")),
    })
}

fn take_id(d: &Design, wanted: &Option<String>, base: &str) -> Result<String, String> {
    match wanted {
        Some(id) if !id.is_empty() => {
            if !is_ident(id) {
                return Err(format!("id '{id}' must be lower_snake_case letters, digits and _ (max 48)"));
            }
            if d.find(id).is_some() || d.handler(id).is_some() || d.pages.iter().any(|p| p.id == *id) {
                return Err(format!("id '{id}' is already used"));
            }
            Ok(id.clone())
        }
        _ => Ok(d.fresh_id(base)),
    }
}

fn reids(d: &Design, n: &mut Node, taken: &mut BTreeSet<String>) {
    let base = n.ty.clone();
    let id = (1..).map(|k| format!("{base}_{k}")).find(|id| !taken.contains(id) && d.find(id).is_none() && d.handler(id).is_none()).unwrap_or_default();
    taken.insert(id.clone());
    n.id = id;
    for c in &mut n.children {
        reids(d, c, taken);
    }
}

/// Apply one op. On error the design is unchanged.
pub fn apply(d: &mut Design, op: Op) -> Result<(), String> {
    apply_get_id(d, op).map(|_| ())
}

/// Apply one op; returns the id it created, if any.
pub fn apply_get_id(d: &mut Design, op: Op) -> Result<Option<String>, String> {
    match op {
        Op::AddNode { parent, index, ty, props, id } => {
            let c = comp(&ty)?;
            if ty == "page" || ty == "slot" {
                return Err("add pages with add_page and layout slots with set_shell, not add_node".into());
            }
            let p = d.find(&parent).ok_or_else(|| unknown("parent node", &parent, d.all_nodes().iter().map(|n| n.id.as_str()).collect()))?;
            let pc = comp(&p.ty)?;
            if !pc.container {
                return Err(format!("{parent} is a {} and cannot hold children; containers: {}", p.ty, containers().join(", ")));
            }
            let mut node = Node::new(&take_id(d, &id, &ty)?, &ty);
            for (k, v) in props {
                node.props.insert(k.clone(), check_prop(c, &k, &v)?);
            }
            let new_id = node.id.clone();
            let p = d.find_mut(&parent).expect("checked");
            let at = index.unwrap_or(p.children.len()).min(p.children.len());
            p.children.insert(at, node);
            Ok(Some(new_id))
        }
        Op::RemoveNode { id } => {
            if d.is_root(&id) {
                return Err(format!("{id} is a page root or layout slot; use remove_page or set_shell"));
            }
            let (parent, i) = d.parent_of(&id).ok_or_else(|| missing_node(d, &id))?;
            d.find_mut(&parent).expect("parent").children.remove(i);
            Ok(None)
        }
        Op::MoveNode { id, parent, index } => {
            let node = d.find(&id).ok_or_else(|| missing_node(d, &id))?.clone();
            if node.ty == "page" || node.ty == "slot" {
                return Err("pages and layout slots cannot be moved into other nodes".into());
            }
            let mut inside = false;
            node.walk(&mut |n, _| inside |= n.id == parent);
            if inside {
                return Err(format!("cannot move {id} into itself or its own children"));
            }
            let p = d.find(&parent).ok_or_else(|| missing_node(d, &parent))?;
            if !comp(&p.ty)?.container {
                return Err(format!("{parent} is a {} and cannot hold children", p.ty));
            }
            let (old_parent, old_i) = d.parent_of(&id).ok_or_else(|| missing_node(d, &id))?;
            let mut at = index.unwrap_or(usize::MAX);
            if old_parent == parent && at > old_i && at != usize::MAX {
                at -= 1; // the index is in terms of the list before removal
            }
            let n = d.find_mut(&old_parent).expect("parent").children.remove(old_i);
            let p = d.find_mut(&parent).expect("checked");
            let at = at.min(p.children.len());
            p.children.insert(at, n);
            Ok(None)
        }
        Op::DuplicateNode { id } => {
            let (parent, i) = d.parent_of(&id).ok_or_else(|| missing_node(d, &id))?;
            let mut copy = d.find(&id).expect("found").clone();
            reids(d, &mut copy, &mut BTreeSet::new());
            let new_id = copy.id.clone();
            d.find_mut(&parent).expect("parent").children.insert(i + 1, copy);
            Ok(Some(new_id))
        }
        Op::SetProp { id, prop, value } => {
            let n = d.find(&id).ok_or_else(|| missing_node(d, &id))?;
            let c = comp(&n.ty)?;
            if value.is_null() {
                check_prop(c, &prop, &c.prop(&prop).map(|p| p.default.clone()).unwrap_or(Value::Null))?;
                d.find_mut(&id).expect("found").props.remove(&prop);
            } else {
                let v = check_prop(c, &prop, &value)?;
                d.find_mut(&id).expect("found").props.insert(prop, v);
            }
            Ok(None)
        }
        Op::SetStyle { id, key, value } => {
            d.find(&id).ok_or_else(|| missing_node(d, &id))?;
            check_style(&key, &value)?;
            let n = d.find_mut(&id).expect("found");
            if value.is_empty() {
                n.style.remove(&key);
            } else {
                n.style.insert(key, value);
            }
            Ok(None)
        }
        Op::Bind { id, prop, var } => {
            let n = d.find(&id).ok_or_else(|| missing_node(d, &id))?;
            let c = comp(&n.ty)?;
            if c.prop(&prop).is_none() {
                return Err(unknown(&format!("prop of {}", c.id), &prop, c.props.iter().map(|p| p.name.as_str()).collect()));
            }
            if !var.is_empty() {
                let v = d.var(&var).ok_or_else(|| unknown("state variable", &var, d.state.iter().map(|v| v.name.as_str()).collect()))?;
                let kind = &c.prop(&prop).expect("checked").kind;
                if !binding_fits(kind, &v.ty) {
                    return Err(format!("{}.{prop} is {kind}; variable {var} is {}", c.id, v.ty));
                }
            }
            let n = d.find_mut(&id).expect("found");
            if var.is_empty() {
                n.bindings.remove(&prop);
            } else {
                n.bindings.insert(prop, var);
            }
            Ok(None)
        }
        Op::AddState { name, ty, default } => {
            if !is_ident(&name) {
                return Err(format!("variable name '{name}' must be lower_snake_case (letters, digits, _)"));
            }
            if d.var(&name).is_some() {
                return Err(format!("variable {name} already exists"));
            }
            if !catalog::STATE_TYPES.contains(&ty.as_str()) {
                return Err(unknown("state type", &ty, catalog::STATE_TYPES.to_vec()));
            }
            let default = check_state_value(&ty, &default)?;
            d.state.push(StateVar { name, ty, default });
            Ok(None)
        }
        Op::RemoveState { name } => {
            let i = d.state.iter().position(|v| v.name == name).ok_or_else(|| unknown("state variable", &name, d.state.iter().map(|v| v.name.as_str()).collect()))?;
            d.state.remove(i);
            fn unbind(n: &mut Node, name: &str) {
                n.bindings.retain(|_, v| v != name);
                n.children.iter_mut().for_each(|c| unbind(c, name));
            }
            d.pages.iter_mut().for_each(|p| unbind(&mut p.root, &name));
            d.shell.values_mut().for_each(|n| unbind(n, &name));
            Ok(None)
        }
        Op::AddHandler { id, kind, params } => {
            if handler_kind(&kind).is_none() {
                return Err(unknown("handler kind", &kind, catalog::HANDLER_KINDS.iter().map(|(k, _, _)| *k).collect()));
            }
            let h = Handler { id: String::new(), kind, params };
            let probs = handler_problems(d, &h, &d.target);
            if let Some(p) = probs.iter().find(|p| p.severity == "error") {
                return Err(p.message.clone());
            }
            let replace = id.as_ref().and_then(|i| d.handlers.iter().position(|h| &h.id == i));
            let id = match replace {
                Some(_) => id.clone().unwrap_or_default(),
                None => take_id(d, &id, "h")?,
            };
            let h = Handler { id: id.clone(), ..h };
            match replace {
                Some(i) => d.handlers[i] = h,
                None => d.handlers.push(h),
            }
            Ok(Some(id))
        }
        Op::RemoveHandler { id } => {
            let i = d.handlers.iter().position(|h| h.id == id).ok_or_else(|| unknown("handler", &id, d.handlers.iter().map(|h| h.id.as_str()).collect()))?;
            d.handlers.remove(i);
            fn drop_ev(n: &mut Node, id: &str) {
                n.events.retain(|_, v| v != id);
                n.children.iter_mut().for_each(|c| drop_ev(c, id));
            }
            d.pages.iter_mut().for_each(|p| drop_ev(&mut p.root, &id));
            d.shell.values_mut().for_each(|n| drop_ev(n, &id));
            Ok(None)
        }
        Op::Connect { id, event, handler } => {
            let n = d.find(&id).ok_or_else(|| missing_node(d, &id))?;
            let c = comp(&n.ty)?;
            if !c.events.contains(&event) {
                return Err(if c.events.is_empty() { format!("{} has no events", c.id) } else { unknown(&format!("event of {}", c.id), &event, c.events.iter().map(String::as_str).collect()) });
            }
            if !handler.is_empty() && d.handler(&handler).is_none() {
                return Err(unknown("handler", &handler, d.handlers.iter().map(|h| h.id.as_str()).collect()));
            }
            let n = d.find_mut(&id).expect("found");
            if handler.is_empty() {
                n.events.remove(&event);
            } else {
                n.events.insert(event, handler);
            }
            Ok(None)
        }
        Op::AddPage { id, title } => {
            let pid = take_id(d, &id, "page")?;
            let root = d.fresh_id(&format!("{pid}_root"));
            let mut node = Node::new(&root, "page");
            node.props.insert("title".into(), json!(title));
            d.pages.push(Page::new(&pid, &title, node));
            Ok(Some(pid))
        }
        Op::RemovePage { id } => {
            if d.pages.len() == 1 {
                return Err("a design needs at least one page".into());
            }
            let i = d.pages.iter().position(|p| p.id == id).ok_or_else(|| unknown("page", &id, d.pages.iter().map(|p| p.id.as_str()).collect()))?;
            d.pages.remove(i);
            Ok(None)
        }
        Op::SetTheme { preset, mode, hue, accent, radius, font } => {
            let mut t = d.theme.clone();
            if let Some(p) = preset {
                if !catalog::PRESETS.iter().any(|x| x.id == p) {
                    return Err(unknown("theme preset", &p, catalog::PRESETS.iter().map(|x| x.id).collect()));
                }
                t.preset = p;
            }
            if let Some(m) = mode {
                if !m.is_empty() && !catalog::MODES.contains(&m.as_str()) {
                    return Err(unknown("theme mode", &m, catalog::MODES.to_vec()));
                }
                t.mode = m;
            }
            if let Some(h) = hue {
                if h > 360 {
                    return Err("hue must be 0-360".into());
                }
                t.hue = Some(h);
            }
            if let Some(a) = accent {
                if !a.is_empty() && !is_hex_color(&a) {
                    return Err(format!("accent must be a colour like #ff8800 (or \"\" for the preset's), got {a}"));
                }
                t.accent = a.to_lowercase();
            }
            if let Some(r) = radius {
                if !catalog::RADII.contains(&r.as_str()) {
                    return Err(unknown("radius", &r, catalog::RADII.to_vec()));
                }
                t.radius = r;
            }
            if let Some(f) = font {
                if !catalog::FONTS.contains(&f.as_str()) {
                    return Err(unknown("font", &f, catalog::FONTS.to_vec()));
                }
                t.font = f;
            }
            d.theme = t;
            Ok(None)
        }
        Op::SetPage { id, title, path, layout, description, hidden } => {
            let i = d.pages.iter().position(|p| p.id == id).ok_or_else(|| unknown("page", &id, d.pages.iter().map(|p| p.id.as_str()).collect()))?;
            if let Some(p) = &path {
                if !p.is_empty() && !is_route(p) {
                    return Err(format!("path '{p}' must look like /about or /items/:id (lowercase, - and _; params as :name)"));
                }
                if !p.is_empty() && d.pages.iter().any(|o| o.id != id && d.route(o) == *p) {
                    return Err(format!("another page already uses {p}"));
                }
            }
            let pg = &mut d.pages[i];
            if let Some(t) = title {
                pg.title = t;
            }
            if let Some(p) = path {
                pg.path = p;
            }
            if let Some(l) = layout {
                pg.layout = l;
            }
            if let Some(x) = description {
                pg.description = x;
            }
            if let Some(h) = hidden {
                pg.hidden = h;
            }
            Ok(None)
        }
        Op::SetShell { slot, enabled } => {
            if !SLOTS.contains(&slot.as_str()) {
                return Err(unknown("layout slot", &slot, SLOTS.to_vec()));
            }
            if enabled {
                if !d.shell.contains_key(&slot) {
                    let id = format!("shell_{slot}");
                    if d.find(&id).is_some() {
                        return Err(format!("id {id} is already used"));
                    }
                    d.shell.insert(slot, Node::new(&id, "slot"));
                    return Ok(Some(id));
                }
            } else {
                d.shell.remove(&slot);
            }
            Ok(None)
        }
        Op::SetResponsive { id, bp, key, value } => {
            d.find(&id).ok_or_else(|| missing_node(d, &id))?;
            if !catalog::BREAKPOINTS.contains(&bp.as_str()) {
                return Err(unknown("breakpoint", &bp, catalog::BREAKPOINTS.to_vec()));
            }
            let tokens = catalog::RESPONSIVE.iter().find(|(k, _)| *k == key).map(|(_, t)| *t).ok_or_else(|| unknown("responsive key", &key, catalog::RESPONSIVE.iter().map(|(k, _)| *k).collect()))?;
            if !value.is_empty() && !tokens.contains(&value.as_str()) {
                return Err(unknown(&format!("token for {key}"), &value, tokens.to_vec()));
            }
            let n = d.find_mut(&id).expect("found");
            let m = n.responsive.entry(bp.clone()).or_default();
            if value.is_empty() {
                m.remove(&key);
            } else {
                m.insert(key, value);
            }
            if m.is_empty() {
                n.responsive.remove(&bp);
            }
            Ok(None)
        }
        Op::AddCollection { name, label, fields } => {
            if !is_ident(&name) {
                return Err(format!("collection name '{name}' must be lower_snake_case"));
            }
            if d.collection(&name).is_some() {
                return Err(format!("collection {name} already exists"));
            }
            let c = Collection { name: name.clone(), label, fields, seed: vec![] };
            let mut probe = d.clone();
            probe.collections.push(c.clone());
            if let Some(e) = collection_problems(&probe, &c).into_iter().find(|p| p.severity == "error") {
                return Err(e.message);
            }
            d.collections.push(c);
            Ok(Some(name))
        }
        Op::RemoveCollection { name } => {
            let i = d.collections.iter().position(|c| c.name == name).ok_or_else(|| unknown("collection", &name, d.collections.iter().map(|c| c.name.as_str()).collect()))?;
            d.collections.remove(i);
            Ok(None)
        }
        Op::AddField { collection, field } => {
            let i = d.collections.iter().position(|c| c.name == collection).ok_or_else(|| unknown("collection", &collection, d.collections.iter().map(|c| c.name.as_str()).collect()))?;
            let mut c = d.collections[i].clone();
            match c.fields.iter().position(|f| f.name == field.name) {
                Some(j) => c.fields[j] = field,
                None => c.fields.push(field),
            }
            let mut probe = d.clone();
            probe.collections[i] = c.clone();
            if let Some(e) = collection_problems(&probe, &c).into_iter().find(|p| p.severity == "error") {
                return Err(e.message);
            }
            d.collections[i] = c;
            Ok(None)
        }
        Op::RemoveField { collection, name } => {
            let c = d.collections.iter_mut().find(|c| c.name == collection).ok_or_else(|| format!("no collection {collection}"))?;
            let before = c.fields.len();
            c.fields.retain(|f| f.name != name);
            if c.fields.len() == before {
                return Err(format!("{collection} has no field {name}"));
            }
            for r in &mut c.seed {
                r.remove(&name);
            }
            Ok(None)
        }
        Op::SetSeed { collection, records } => {
            let c = d.collection(&collection).ok_or_else(|| unknown("collection", &collection, d.collections.iter().map(|c| c.name.as_str()).collect()))?;
            for (i, r) in records.iter().enumerate() {
                let errs = validate_record(c, r);
                if let Some((f, e)) = errs.into_iter().next() {
                    return Err(format!("seed record {i}: {f}: {e}"));
                }
            }
            if records.len() > 500 {
                return Err("at most 500 seed records".into());
            }
            d.collections.iter_mut().find(|c| c.name == collection).expect("found").seed = records;
            Ok(None)
        }
        Op::SetBackend { backend } => {
            if !backend.is_empty() && !catalog::BACKENDS.contains(&backend.as_str()) {
                return Err(unknown("backend", &backend, catalog::BACKENDS.to_vec()));
            }
            d.backend = backend;
            Ok(None)
        }
        Op::SetTarget { target } => {
            let target = if target == "python-desktop" { "python-fastapi".to_string() } else { target };
            if !catalog::TARGETS.contains(&target.as_str()) {
                return Err(unknown("target", &target, catalog::TARGETS.to_vec()));
            }
            d.target = target;
            Ok(None)
        }
    }
}

fn missing_node(d: &Design, id: &str) -> String {
    unknown("node", id, d.all_nodes().iter().map(|n| n.id.as_str()).collect())
}

fn containers() -> Vec<&'static str> {
    catalog::catalog().iter().filter(|c| c.container && c.id != "page").map(|c| c.id.as_str()).collect()
}

/// May a prop of this kind show a variable of this type?
pub fn binding_fits(prop_kind: &str, var_ty: &str) -> bool {
    match prop_kind {
        "bool" => var_ty == "bool",
        "number" | "int" => var_ty == "int" || var_ty == "number",
        "list" | "icon" | "enum" | "color" | "page" | "pages" | "field" | "fields" | "collection" => var_ty == "string",
        "records" => var_ty == "list",
        "record" => var_ty == "record",
        _ => var_ty != "list" && var_ty != "record", // text shows any scalar
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyReport {
    pub design: Design,
    /// Ops that failed, by index, with the reason; the others were applied in order.
    pub errors: Vec<(usize, String)>,
    /// Ids created, by op index.
    pub created: Vec<(usize, String)>,
    pub problems: Vec<Problem>,
}

/// Apply a batch, skipping failed ops (each reported), then validate.
pub fn apply_all(mut d: Design, ops: Vec<Op>) -> ApplyReport {
    let mut errors = Vec::new();
    let mut created = Vec::new();
    for (i, op) in ops.into_iter().enumerate() {
        match apply_get_id(&mut d, op) {
            Ok(Some(id)) => created.push((i, id)),
            Ok(None) => {}
            Err(e) => errors.push((i, e)),
        }
    }
    let target = d.target.clone();
    let problems = validate_for(&d, &target);
    ApplyReport { design: d, errors, created, problems }
}

/// Parse ops leniently: a JSON array or a single op object.
pub fn parse_ops(v: Value) -> Result<Vec<Op>, String> {
    let list = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => return Err("ops must be a JSON array of objects with an \"op\" field".into()),
    };
    list.into_iter()
        .enumerate()
        .map(|(i, o)| {
            let name = o.get("op").and_then(Value::as_str).unwrap_or_default().to_string();
            serde_json::from_value::<Op>(o).map_err(|e| {
                let names: Vec<&str> = OP_NAMES.iter().map(|(n, _)| *n).collect();
                if names.contains(&name.as_str()) {
                    format!("op {i} ({name}): {e}")
                } else {
                    format!("op {i}: {}", unknown("op", &name, names))
                }
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Problem {
    /// error | warning
    pub severity: String,
    /// Node, handler or variable id the problem is about ("" = the design).
    pub at: String,
    pub message: String,
}

fn problem(sev: &str, at: &str, msg: impl Into<String>) -> Problem {
    Problem { severity: sev.into(), at: at.into(), message: msg.into() }
}

/// Validate for the design's own target.
pub fn validate(d: &Design) -> Vec<Problem> {
    validate_for(d, &d.target)
}

const FORBIDDEN_CODE: &[&str] = &["system(", "popen(", "os.system", "subprocess", "child_process", "execve", "<user-code", "</user-code>", "Runtime.getRuntime"];
pub const CUSTOM_CODE_MAX: usize = 8 * 1024;

pub fn validate_for(d: &Design, target: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let backend_only = matches!(target, "node-express" | "rust-axum");
    if !catalog::ALL_TARGETS.contains(&target) {
        out.push(problem("error", "", unknown("target", target, catalog::ALL_TARGETS.to_vec())));
    }
    if d.pages.is_empty() {
        out.push(problem("error", "", "the design has no pages"));
    }
    let mut ids = BTreeSet::new();
    let mut routes = BTreeSet::new();
    let device = catalog::DEVICE_TARGETS.contains(&target);
    for p in &d.pages {
        if !is_ident(&p.id) || !ids.insert(p.id.clone()) {
            out.push(problem("error", &p.id, format!("page id '{}' is not a unique lower_snake_case name", p.id)));
        }
        if p.root.ty != "page" {
            out.push(problem("error", &p.root.id, "a page's root must be a page node"));
        }
        if !p.path.is_empty() && !is_route(&p.path) {
            out.push(problem("error", &p.id, format!("path '{}' must look like /about or /items/:id", p.path)));
        }
        if !routes.insert(d.route(p)) {
            out.push(problem("error", &p.id, format!("two pages use the route {}", d.route(p))));
        }
        if device && !route_params(&d.route(p)).is_empty() {
            out.push(problem("warning", &p.id, "route params are ignored on device targets"));
        }
    }
    if d.pages.first().is_some_and(|p| !route_params(&d.route(p)).is_empty()) {
        out.push(problem("error", &d.pages[0].id, "the first page is the home page and cannot have :params"));
    }
    for (slot, n) in &d.shell {
        if !SLOTS.contains(&slot.as_str()) {
            out.push(problem("error", &n.id, unknown("layout slot", slot, SLOTS.to_vec())));
        }
        if n.ty != "slot" {
            out.push(problem("error", &n.id, "a layout slot's root must be a slot node"));
        }
    }
    let mut cols = BTreeSet::new();
    for c in &d.collections {
        if !cols.insert(c.name.clone()) {
            out.push(problem("error", &c.name, format!("two collections are called {}", c.name)));
        }
        out.extend(collection_problems(d, c));
        if device {
            out.push(problem("warning", &c.name, format!("collections are not available on {target}; collection {} is left out", c.name)));
        }
    }
    if !d.backend.is_empty() {
        if !catalog::BACKENDS.contains(&d.backend.as_str()) {
            out.push(problem("error", "", unknown("backend", &d.backend, catalog::BACKENDS.to_vec())));
        } else if !catalog::target_info(target).is_some_and(|t| t.pairs) {
            out.push(problem("warning", "", format!("{target} does not pair with a backend; {} is ignored", d.backend)));
        }
    }
    if !d.theme.mode.is_empty() && !catalog::MODES.contains(&d.theme.mode.as_str()) {
        out.push(problem("error", "", unknown("theme mode", &d.theme.mode, catalog::MODES.to_vec())));
    }
    if d.theme.hue.is_some_and(|h| h > 360) {
        out.push(problem("error", "", "hue must be 0-360"));
    }
    let mut vars = BTreeSet::new();
    for v in &d.state {
        if !is_ident(&v.name) || !vars.insert(v.name.clone()) {
            out.push(problem("error", &v.name, format!("variable '{}' is not a unique lower_snake_case name", v.name)));
        }
        if device && (v.ty == "list" || v.ty == "record") {
            out.push(problem("error", &v.name, format!("{} variables are not available on {target}", v.ty)));
        }
        if !catalog::STATE_TYPES.contains(&v.ty.as_str()) {
            out.push(problem("error", &v.name, unknown("state type", &v.ty, catalog::STATE_TYPES.to_vec())));
        } else if let Err(e) = check_state_value(&v.ty, &v.default) {
            out.push(problem("error", &v.name, e));
        }
    }
    for h in &d.handlers {
        if !is_ident(&h.id) || !ids.insert(h.id.clone()) {
            out.push(problem("error", &h.id, format!("handler id '{}' is not a unique lower_snake_case name", h.id)));
        }
        out.extend(handler_problems(d, h, target));
    }
    let trees: Vec<(&Node, String)> = d.pages.iter().map(|p| (&p.root, d.route(p))).chain(d.shell.values().map(|n| (n, String::new()))).collect();
    for (root, route) in trees {
        root.walk(&mut |n, depth| {
            if !is_ident(&n.id) || !ids.insert(n.id.clone()) {
                out.push(problem("error", &n.id, format!("node id '{}' is not a unique lower_snake_case name", n.id)));
            }
            let Some(c) = component(&n.ty) else {
                out.push(problem("error", &n.id, unknown("component type", &n.ty, catalog::catalog().iter().map(|c| c.id.as_str()).collect())));
                return;
            };
            if (n.ty == "page" || n.ty == "slot") && depth > 0 {
                out.push(problem("error", &n.id, "pages and layout slots can only be roots"));
            }
            data_prop_problems(d, n, c, &route, &mut out);
            for (bp, m) in &n.responsive {
                if !catalog::BREAKPOINTS.contains(&bp.as_str()) {
                    out.push(problem("error", &n.id, unknown("breakpoint", bp, catalog::BREAKPOINTS.to_vec())));
                }
                for (k, v) in m {
                    match catalog::RESPONSIVE.iter().find(|(key, _)| key == k) {
                        None => out.push(problem("error", &n.id, unknown("responsive key", k, catalog::RESPONSIVE.iter().map(|(k, _)| *k).collect()))),
                        Some((_, t)) if !t.contains(&v.as_str()) => out.push(problem("error", &n.id, unknown(&format!("token for {k}"), v, t.to_vec()))),
                        _ => {}
                    }
                }
            }
            if !c.supports(target) && !backend_only {
                out.push(problem("warning", &n.id, format!("{} is not available for {target} (works on: {}); it is left out of the output", c.title, c.targets.join(", "))));
            }
            if !c.container && !n.children.is_empty() {
                out.push(problem("error", &n.id, format!("a {} cannot hold children", n.ty)));
            }
            for (k, v) in &n.props {
                if let Err(e) = check_prop(c, k, v) {
                    out.push(problem("error", &n.id, e));
                }
            }
            for (k, v) in &n.style {
                if let Err(e) = check_style(k, v) {
                    out.push(problem("error", &n.id, e));
                }
            }
            for (prop, var) in &n.bindings {
                match (c.prop(prop), d.var(var)) {
                    (None, _) => out.push(problem("error", &n.id, unknown(&format!("prop of {}", c.id), prop, c.props.iter().map(|p| p.name.as_str()).collect()))),
                    (_, None) => out.push(problem("error", &n.id, unknown("state variable", var, d.state.iter().map(|v| v.name.as_str()).collect()))),
                    (Some(p), Some(v)) if !binding_fits(&p.kind, &v.ty) => out.push(problem("error", &n.id, format!("{}.{prop} is {}; variable {var} is {}", c.id, p.kind, v.ty))),
                    _ => {}
                }
            }
            for (ev, h) in &n.events {
                if !c.events.contains(ev) {
                    out.push(problem("error", &n.id, unknown(&format!("event of {}", c.id), ev, c.events.iter().map(String::as_str).collect())));
                }
                if d.handler(h).is_none() {
                    out.push(problem("error", &n.id, unknown("handler", h, d.handlers.iter().map(|h| h.id.as_str()).collect())));
                }
            }
            if n.ty == "tabs" {
                let labels = n.prop("labels").as_array().map(Vec::len).unwrap_or(0);
                if labels != n.children.len() {
                    out.push(problem("warning", &n.id, format!("tabs has {labels} labels but {} children (one child per tab)", n.children.len())));
                }
            }
            if !c.value.is_empty() && !n.bindings.contains_key(&c.value) && !n.events.is_empty() && matches!(n.ty.as_str(), "slider" | "number_input" | "joystick") {
                out.push(problem("warning", &n.id, format!("bind {}.{} to a variable so handlers can use its value", n.id, c.value)));
            }
        });
    }
    out
}

fn str_param<'a>(h: &'a Handler, k: &str) -> &'a str {
    h.params.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// Problems with one handler's params.
pub fn handler_problems(d: &Design, h: &Handler, target: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let Some(spec) = handler_kind(&h.kind) else {
        out.push(problem("error", &h.id, unknown("handler kind", &h.kind, catalog::HANDLER_KINDS.iter().map(|(k, _, _)| *k).collect())));
        return out;
    };
    let names: Vec<&str> = spec.iter().map(|s| s.split(':').next().unwrap_or_default().trim_end_matches('?')).collect();
    for k in h.params.keys() {
        if !names.contains(&k.as_str()) {
            out.push(problem("error", &h.id, unknown(&format!("param of {}", h.kind), k, names.clone())));
        }
    }
    for s in spec.iter() {
        let (name, ty) = s.split_once(':').unwrap_or((s, "string"));
        let optional = name.ends_with('?');
        let name = name.trim_end_matches('?');
        let v = h.params.get(name);
        let Some(v) = v.filter(|v| !v.is_null() && v.as_str() != Some("")) else {
            if !optional {
                out.push(problem("error", &h.id, format!("{} needs {name}", h.kind)));
            }
            continue;
        };
        match ty {
            "var" => {
                let n = v.as_str().unwrap_or_default();
                if d.var(n).is_none() {
                    out.push(problem("error", &h.id, unknown("state variable", n, d.state.iter().map(|v| v.name.as_str()).collect())));
                }
            }
            "collection" => {
                let n = v.as_str().unwrap_or_default();
                if d.collection(n).is_none() {
                    out.push(problem("error", &h.id, unknown("collection", n, d.collections.iter().map(|c| c.name.as_str()).collect())));
                }
            }
            "mapping" => {
                if !v.as_object().is_some_and(|m| m.values().all(Value::is_string)) {
                    out.push(problem("error", &h.id, format!("{name} must be an object of names to text, e.g. {{\"id\": \"selected_id\"}}")));
                }
            }
            "page" => {
                let n = v.as_str().unwrap_or_default();
                if !d.pages.iter().any(|p| p.id == n) {
                    out.push(problem("error", &h.id, unknown("page", n, d.pages.iter().map(|p| p.id.as_str()).collect())));
                }
            }
            "handler" => {
                let n = v.as_str().unwrap_or_default();
                if d.handler(n).is_none() || n == h.id {
                    out.push(problem("error", &h.id, unknown("handler to run", n, d.handlers.iter().filter(|x| x.id != h.id).map(|h| h.id.as_str()).collect())));
                } else if d.handler(n).is_some_and(|x| x.kind == "timer") {
                    out.push(problem("error", &h.id, "a timer cannot run another timer"));
                }
            }
            "pin" => match v.as_i64() {
                Some(p) if (0..=48).contains(&p) => {
                    if target == "esp32-arduino" || target == "micropython" {
                        if (6..=11).contains(&p) {
                            out.push(problem("warning", &h.id, format!("GPIO {p} is wired to the flash chip on most ESP32 boards; pick another pin")));
                        }
                        if (34..=39).contains(&p) && h.kind == "gpio_write" {
                            out.push(problem("error", &h.id, format!("GPIO {p} is input-only on the ESP32")));
                        }
                    }
                }
                _ => out.push(problem("error", &h.id, format!("pin must be a GPIO number 0-48, got {v}"))),
            },
            "int" | "number" => {
                if v.as_f64().is_none_or(|f| f < 0.0 || (ty == "int" && f.fract() != 0.0)) {
                    out.push(problem("error", &h.id, format!("{name} must be a positive number, got {v}")));
                }
            }
            "map" => match v.as_object() {
                Some(m) => {
                    for (t, code) in m {
                        let code = code.as_str().unwrap_or_default();
                        if !catalog::ALL_TARGETS.contains(&t.as_str()) && t != "python-desktop" {
                            out.push(problem("error", &h.id, unknown("target in code", t, catalog::ALL_TARGETS.to_vec())));
                        }
                        if code.len() > CUSTOM_CODE_MAX {
                            out.push(problem("error", &h.id, format!("custom code for {t} is {} bytes (max {CUSTOM_CODE_MAX})", code.len())));
                        }
                        if let Some(bad) = FORBIDDEN_CODE.iter().find(|b| code.contains(*b)) {
                            out.push(problem("error", &h.id, format!("custom code for {t} contains '{bad}', which generated code does not allow")));
                        }
                    }
                }
                None => out.push(problem("error", &h.id, "code must be an object: {\"<target>\": \"code\"}")),
            },
            t if t.starts_with("enum(") => {
                let opts = catalog::split_list(t.trim_start_matches("enum(").trim_end_matches(')'));
                let s = v.as_str().unwrap_or_default();
                if !opts.iter().any(|o| o == s) {
                    out.push(problem("error", &h.id, unknown(&format!("{name} of {}", h.kind), s, opts.iter().map(String::as_str).collect())));
                }
            }
            _ => {}
        }
    }
    if catalog::APP_KINDS.contains(&h.kind.as_str()) && catalog::DEVICE_TARGETS.contains(&target) {
        out.push(problem("error", &h.id, format!("{} handlers are not available on {target}", h.kind)));
    }
    if h.kind == "navigate" {
        if let Some(p) = d.page(str_param(h, "page")) {
            let want = route_params(&d.route(p));
            let given: Vec<String> = h.params.get("params").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
            for g in &given {
                if !want.contains(g) {
                    out.push(problem("error", &h.id, format!("page {} has no :{g} in its route {}", p.id, d.route(p))));
                }
            }
            for (k, var) in h.params.get("params").and_then(Value::as_object).into_iter().flatten() {
                if d.var(var.as_str().unwrap_or_default()).is_none() {
                    out.push(problem("error", &h.id, format!("param {k}: {}", unknown("state variable", var.as_str().unwrap_or_default(), d.state.iter().map(|v| v.name.as_str()).collect()))));
                }
            }
            for w in want.iter().filter(|w| !given.contains(w)) {
                out.push(problem("warning", &h.id, format!("page {} needs :{w}; add params {{\"{w}\": \"<variable>\"}}", p.id)));
            }
        }
    }
    if h.kind == "crud" {
        let has = |k: &str| h.params.get(k).is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()));
        let need = match str_param(h, "action") {
            "list" if !has("var") => Some("list needs var (a list variable)"),
            "get" if !has("var") || !(has("id_var") || has("id_param")) => Some("get needs var and id_var or id_param"),
            "create" | "update" if !has("record_var") => Some("create/update need record_var (a record variable)"),
            "delete" if !(has("id_var") || has("id_param") || has("record_var")) => Some("delete needs id_var, id_param or record_var"),
            _ => None,
        };
        if let Some(m) = need {
            out.push(problem("error", &h.id, m));
        }
        let want_ty = match str_param(h, "action") {
            "list" => "list",
            _ => "record",
        };
        if let Some(v) = d.var(str_param(h, "var")) {
            if v.ty != want_ty {
                out.push(problem("error", &h.id, format!("var {} should be a {want_ty} variable", v.name)));
            }
        }
        if let Some(v) = d.var(str_param(h, "record_var")) {
            if v.ty != "record" {
                out.push(problem("error", &h.id, format!("record_var {} should be a record variable", v.name)));
            }
        }
    }
    if h.kind == "timer" && h.params.get("interval_ms").and_then(Value::as_f64).is_some_and(|f| f < 20.0) {
        out.push(problem("error", &h.id, "timer interval must be at least 20 ms"));
    }
    if h.kind == "http_call" && !str_param(h, "url").is_empty() && !(str_param(h, "url").starts_with("http://") || str_param(h, "url").starts_with("https://") || str_param(h, "url").starts_with('/')) {
        out.push(problem("error", &h.id, "url must start with http://, https:// or /"));
    }
    if h.kind == "ws_send" && !(str_param(h, "url").starts_with("ws://") || str_param(h, "url").starts_with("wss://") || str_param(h, "url").is_empty()) {
        out.push(problem("error", &h.id, "url must start with ws:// or wss://"));
    }
    if h.kind == "custom_code" && h.params.get("code").and_then(Value::as_object).is_some_and(|m| !m.is_empty() && !m.contains_key(target)) && catalog::TARGETS.contains(&target) {
        out.push(problem("warning", &h.id, format!("no custom code for {target}; it generates an empty function to fill in")));
    }
    out
}

/// Check one record against a collection's field rules: (field, message) pairs.
/// The generated frontends and backends apply the same rules with the same messages.
pub fn validate_record(c: &Collection, r: &BTreeMap<String, Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for k in r.keys() {
        if k != "id" && c.field(k).is_none() {
            out.push((k.clone(), "is not a field".into()));
        }
    }
    for f in &c.fields {
        let v = r.get(&f.name).filter(|v| !v.is_null() && v.as_str() != Some(""));
        let Some(v) = v else {
            if f.required {
                out.push((f.name.clone(), "is required".into()));
            }
            continue;
        };
        if let Some(e) = field_error(f, v) {
            out.push((f.name.clone(), e));
        }
    }
    out
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && s.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn num_text(f: f64) -> String {
    catalog::num(f).to_string()
}

/// The message for a non-empty value that breaks a field's rule.
pub fn field_error(f: &Field, v: &Value) -> Option<String> {
    let s = v.as_str();
    match f.ty.as_str() {
        "int" | "number" | "ref" => {
            let Some(n) = v.as_f64() else { return Some("must be a number".into()) };
            if (f.ty == "int" || f.ty == "ref") && n.fract() != 0.0 {
                return Some("must be a whole number".into());
            }
            if f.min.is_some_and(|m| n < m) {
                return Some(format!("must be at least {}", num_text(f.min.unwrap_or_default())));
            }
            if f.max.is_some_and(|m| n > m) {
                return Some(format!("must be at most {}", num_text(f.max.unwrap_or_default())));
            }
            None
        }
        "bool" => (!v.is_boolean()).then(|| "must be true or false".into()),
        _ => {
            let Some(s) = s else { return Some("must be text".into()) };
            let len = s.chars().count() as f64;
            if f.min.is_some_and(|m| len < m) {
                return Some(format!("must be at least {} characters", num_text(f.min.unwrap_or_default())));
            }
            if f.max.is_some_and(|m| len > m) {
                return Some(format!("must be at most {} characters", num_text(f.max.unwrap_or_default())));
            }
            match f.ty.as_str() {
                "email" if !(s.contains('@') && s.rsplit('@').next().is_some_and(|d| d.contains('.')) && !s.contains(' ')) => Some("must be an email address".into()),
                "url" if !(s.starts_with("http://") || s.starts_with("https://")) => Some("must be a URL (http:// or https://)".into()),
                "date" if !is_date(s) => Some("must be a date (YYYY-MM-DD)".into()),
                "datetime" if !(s.len() >= 16 && is_date(&s[..10]) && s.as_bytes()[10] == b'T') => Some("must be a date and time (YYYY-MM-DDTHH:MM)".into()),
                "enum" if !f.options.iter().any(|o| o == s) => Some(format!("must be one of: {}", f.options.join(", "))),
                _ => None,
            }
        }
    }
}

/// Problems with a collection's definition and seed.
pub fn collection_problems(d: &Design, c: &Collection) -> Vec<Problem> {
    let mut out = Vec::new();
    let at = c.name.as_str();
    if !is_ident(&c.name) {
        out.push(problem("error", at, format!("collection name '{}' must be lower_snake_case", c.name)));
    }
    if c.fields.is_empty() {
        out.push(problem("error", at, format!("collection {} needs at least one field", c.name)));
    }
    let mut names = BTreeSet::new();
    for f in &c.fields {
        if !is_ident(&f.name) || f.name == "id" || !names.insert(f.name.clone()) {
            out.push(problem("error", at, format!("field '{}' must be a unique lower_snake_case name other than id", f.name)));
        }
        if !catalog::FIELD_TYPES.contains(&f.ty.as_str()) {
            out.push(problem("error", at, unknown(&format!("type of field {}", f.name), &f.ty, catalog::FIELD_TYPES.to_vec())));
        }
        if f.ty == "enum" && (f.options.is_empty() || f.options.iter().any(|o| o.is_empty() || o.len() > 80)) {
            out.push(problem("error", at, format!("enum field {} needs options (1-80 characters each)", f.name)));
        }
        if f.ty == "ref" && d.collection(&f.r#ref).is_none() {
            out.push(problem("error", at, format!("field {}: {}", f.name, unknown("collection to reference", &f.r#ref, d.collections.iter().map(|c| c.name.as_str()).collect()))));
        }
        if let (Some(a), Some(b)) = (f.min, f.max) {
            if a > b {
                out.push(problem("error", at, format!("field {}: min is above max", f.name)));
            }
        }
        if f.label.len() > 120 {
            out.push(problem("error", at, format!("field {}: label is too long", f.name)));
        }
    }
    for (i, r) in c.seed.iter().enumerate() {
        for (f, e) in validate_record(c, r) {
            out.push(problem("error", at, format!("seed record {i}: {f} {e}")));
        }
    }
    out
}

/// Data props (page, collection, field…) must name things that exist.
fn data_prop_problems(d: &Design, n: &Node, c: &Component, route: &str, out: &mut Vec<Problem>) {
    let coll_name = n.prop("collection").as_str().unwrap_or_default().to_string();
    let coll = d.collection(&coll_name);
    for p in &c.props {
        let v = n.prop(&p.name);
        let names: Vec<String> = match &v {
            Value::String(s) if !s.is_empty() => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            _ => vec![],
        };
        for name in names {
            match p.kind.as_str() {
                "page" | "pages" => match d.page(&name) {
                    None => out.push(problem("error", &n.id, format!("{}.{}: {}", n.ty, p.name, unknown("page", &name, d.pages.iter().map(|p| p.id.as_str()).collect())))),
                    Some(pg) if p.name == "link_to" && !route_params(&d.route(pg)).contains(&"id".to_string()) => {
                        out.push(problem("warning", &n.id, format!("{}.link_to: page {} has no :id in its route {}", n.ty, pg.id, d.route(pg))))
                    }
                    _ => {}
                },
                "collection" if d.collection(&name).is_none() => out.push(problem("error", &n.id, format!("{}.{}: {}", n.ty, p.name, unknown("collection", &name, d.collections.iter().map(|c| c.name.as_str()).collect())))),
                "field" | "fields" => match coll {
                    Some(col) if name != "id" && col.field(&name).is_none() => out.push(problem("error", &n.id, format!("{}.{}: {}", n.ty, p.name, unknown(&format!("field of {}", col.name), &name, col.fields.iter().map(|f| f.name.as_str()).collect())))),
                    None => out.push(problem("error", &n.id, format!("{}.{} needs a collection first", n.ty, p.name))),
                    _ => {}
                },
                _ => {}
            }
        }
    }
    let needs_coll = matches!(n.ty.as_str(), "kanban_column" | "collection_form" | "record_detail");
    let coll_or_rows = matches!(n.ty.as_str(), "data_table" | "card_grid");
    if (needs_coll || coll_or_rows) && coll_name.is_empty() && !(coll_or_rows && n.bindings.contains_key("rows")) && !(n.ty == "record_detail" && n.bindings.contains_key("record")) {
        out.push(problem("error", &n.id, format!("{} needs a collection{}", n.ty, if coll_or_rows { " (or rows bound to a list variable)" } else { "" })));
    }
    let edit = (n.ty == "collection_form" && n.prop("mode").as_str() == Some("edit") && !n.bindings.contains_key("value")) || (n.ty == "record_detail" && !n.bindings.contains_key("record"));
    if edit && !route.is_empty() && !route_params(route).contains(&"id".to_string()) {
        out.push(problem("warning", &n.id, format!("{} reads the record id from the route, but {route} has no :id", n.ty)));
    }
}

const OP_NAMES: &[(&str, &str)] = &[
    ("add_node", "{parent, type, index?, props?, id?} add a component inside a container"),
    ("remove_node", "{id}"),
    ("move_node", "{id, parent, index?}"),
    ("duplicate_node", "{id} copy next to itself"),
    ("set_prop", "{id, prop, value} value null = default"),
    ("set_style", "{id, key, value} tokens only; \"\" removes"),
    ("bind", "{id, prop, var} show a state variable in a prop; inputs write it back; var \"\" unbinds"),
    ("add_state", "{name, type: bool|int|number|string, default?}"),
    ("remove_state", "{name}"),
    ("add_handler", "{kind, params, id?} same id replaces"),
    ("remove_handler", "{id}"),
    ("connect", "{id, event, handler} handler \"\" disconnects"),
    ("add_page", "{title, id?}"),
    ("remove_page", "{id}"),
    ("set_page", "{id, title?, path? (/items/:id), layout?, description?, hidden?}"),
    ("set_shell", "{slot: header|sidebar|footer, enabled} root id shell_<slot>"),
    ("set_responsive", "{id, bp: sm|md|lg, key: direction|columns|hidden|size|width|gap, value} \"\" removes"),
    ("add_collection", "{name, label?, fields: [{name, type, required?, min?, max?, options?, ref?}]}"),
    ("remove_collection", "{name}"),
    ("add_field", "{collection, field} same name replaces"),
    ("remove_field", "{collection, name}"),
    ("set_seed", "{collection, records: [{field: value}]}"),
    ("set_theme", "{preset?, mode?: light|dark|auto, hue? 0-360 (brand), accent?, radius?, font?}"),
    ("set_target", "{target}"),
    ("set_backend", "{backend: node-express|python-fastapi|rust-axum|\"\"}"),
];

/// Ops useful in a domain (the others still work).
fn domain_ops(domain: &str) -> Vec<&'static str> {
    let base = ["add_node", "remove_node", "move_node", "duplicate_node", "set_prop", "set_style", "bind", "add_state", "remove_state", "add_handler", "remove_handler", "connect", "add_page", "remove_page", "set_theme", "set_target"];
    let extra: &[&str] = match domain {
        "device" => &[],
        "website" => &["set_page", "set_shell", "set_responsive", "add_collection", "add_field", "set_seed"],
        _ => &["set_page", "set_shell", "set_responsive", "add_collection", "remove_collection", "add_field", "remove_field", "set_seed", "set_backend"],
    };
    base.iter().chain(extra).copied().collect()
}

/// A compact JSON description of every op, component, token and handler kind, for model prompts.
pub fn ops_schema() -> Value {
    ops_schema_for("")
}

/// The schema for one domain (website | webapp | app | device; "" = everything):
/// only the components, ops and handler kinds that make sense there, so small models get a short prompt.
pub fn ops_schema_for(domain: &str) -> Value {
    let probe = match domain {
        "device" => "esp32-arduino",
        "website" => "website-static",
        "webapp" | "app" => "react",
        _ => "",
    };
    let ops_list = if domain.is_empty() { OP_NAMES.iter().map(|(n, _)| *n).collect() } else { domain_ops(domain) };
    let ops: Map<String, Value> = OP_NAMES.iter().filter(|(n, _)| ops_list.contains(n)).map(|(n, s)| (n.to_string(), json!(s))).collect();
    let mut comps = Map::new();
    let skip_groups: &[&str] = match domain {
        "device" => &["Marketing", "Navigation", "Data", "Feedback"],
        "website" => &[],
        _ => &[],
    };
    let skip_types: &[&str] = match domain {
        "website" => &["joystick", "color_picker", "file_upload", "led", "gauge", "number_input", "slider", "log", "chart", "kanban_column", "calendar_month"],
        "device" => &["hero", "markdown", "map_placeholder", "video_embed", "avatar", "tooltip", "date_picker", "search_box", "textarea", "pie_chart"],
        _ => &[],
    };
    for c in catalog::catalog().iter().filter(|c| c.id != "slot" && (probe.is_empty() || c.supports(probe)) && !skip_groups.contains(&c.group.as_str()) && !skip_types.contains(&c.id.as_str())) {
        let props: Map<String, Value> = c
            .props
            .iter()
            .map(|p| {
                let ty = match p.kind.as_str() {
                    "enum" | "icon" => p.options.join("|"),
                    k => match (p.min, p.max) {
                        (Some(a), Some(b)) => format!("{k} {a}..{b}"),
                        _ => k.to_string(),
                    },
                };
                (p.name.clone(), json!(format!("{ty} = {}", p.default)))
            })
            .collect();
        let mut o = json!({ "about": c.about, "props": props });
        if c.container {
            o["container"] = json!(true);
        }
        if !c.events.is_empty() {
            o["events"] = json!(c.events);
        }
        if !c.value.is_empty() {
            o["value"] = json!(c.value);
        }
        if probe.is_empty() && c.targets.len() < catalog::TARGETS.len() {
            o["targets"] = json!(if c.targets.len() == catalog::WEB_TARGETS.len() { vec!["web".to_string()] } else if c.targets.len() == catalog::SITE_TARGETS.len() { vec!["site (no MCUs)".to_string()] } else if c.targets.len() == catalog::APP_TARGETS.len() { vec!["app (live data)".to_string()] } else { c.targets.clone() });
        }
        comps.insert(c.id.clone(), o);
    }
    let style: Map<String, Value> = catalog::STYLE.iter().map(|(k, v)| (k.to_string(), json!(v.join("|") + if *k == "width" { "|<n>px" } else { "" }))).collect();
    let handlers: Map<String, Value> = catalog::HANDLER_KINDS
        .iter()
        .filter(|(k, _, _)| match domain {
            "device" => !catalog::APP_KINDS.contains(k),
            "website" => !matches!(*k, "gpio_write" | "gpio_read" | "crud" | "auth_login" | "auth_logout" | "ws_send"),
            "webapp" | "app" => !matches!(*k, "gpio_write" | "gpio_read"),
            _ => true,
        })
        .map(|(k, p, a)| (k.to_string(), json!({ "params": p, "about": a })))
        .collect();
    let mut extra = Map::new();
    if domain != "device" {
        extra.insert("responsive".into(), json!(catalog::RESPONSIVE.iter().map(|(k, v)| (k.to_string(), json!(v.join("|")))).collect::<Map<String, Value>>()));
        extra.insert("field_types".into(), json!(catalog::FIELD_TYPES));
        extra.insert("modes".into(), json!(catalog::MODES));
    }
    let targets: Vec<&str> = match domain {
        "device" => catalog::DEVICE_TARGETS.to_vec(),
        "website" => vec!["website-static", "html"],
        "webapp" => vec!["react", "vue", "sveltekit", "svelte", "html"],
        "app" => vec!["tauri-app", "react", "vue"],
        _ => catalog::TARGETS.to_vec(),
    };
    json!({
        "ops": ops,
        "components": comps,
        "style": style,
        "handlers": handlers,
        "extra": extra,
        "state_types": catalog::STATE_TYPES,
        "themes": catalog::PRESETS.iter().map(|p| p.id).collect::<Vec<_>>(),
        "targets": targets,
        "backends": if domain == "device" || domain == "website" { vec![] } else { catalog::BACKENDS.to_vec() },
        "example": [
            {"op": "add_state", "name": "led", "type": "bool", "default": false},
            {"op": "add_handler", "id": "led_out", "kind": "gpio_write", "params": {"pin": 2, "var": "led"}},
            {"op": "add_node", "parent": "page_1", "type": "toggle", "id": "led_switch", "props": {"label": "LED"}},
            {"op": "bind", "id": "led_switch", "prop": "value", "var": "led"},
            {"op": "connect", "id": "led_switch", "event": "change", "handler": "led_out"}
        ]
    })
}

fn short(v: &Value) -> String {
    let s = match v {
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    };
    if s.chars().count() > 40 {
        s.chars().take(37).collect::<String>() + "…\""
    } else {
        s
    }
}

/// The design as a compact tree, for model context.
pub fn design_summary(d: &Design) -> String {
    let mut s = format!("design {:?} target={} theme={}\n", d.name, d.target, d.theme.preset);
    if !d.state.is_empty() {
        s += "state: ";
        s += &d.state.iter().map(|v| format!("{}:{}={}", v.name, v.ty, short(&v.default))).collect::<Vec<_>>().join(", ");
        s += "\n";
    }
    if !d.backend.is_empty() {
        s += &format!("backend={}\n", d.backend);
    }
    for c in &d.collections {
        let f: Vec<String> = c.fields.iter().map(|f| format!("{}:{}{}", f.name, f.ty, if f.required { "!" } else { "" })).collect();
        s += &format!("collection {} ({}) {} records\n", c.name, f.join(" "), c.seed.len());
    }
    for h in &d.handlers {
        let params: Vec<String> = h.params.iter().map(|(k, v)| format!("{k}={}", if k == "code" { "…".into() } else { short(v) })).collect();
        s += &format!("handler {} {} {}\n", h.id, h.kind, params.join(" "));
    }
    let trees: Vec<(String, &Node)> = d
        .pages
        .iter()
        .map(|p| (format!("page {} {:?} {}{}", p.id, p.title, d.route(p), if p.layout { "" } else { " nolayout" }), &p.root))
        .chain(d.shell.iter().map(|(k, n)| (format!("shell {k}"), n)))
        .collect();
    for (head, root) in trees {
        s += &head;
        s += "\n";
        root.walk(&mut |n, depth| {
            let mut line = format!("{}{} {}", "  ".repeat(depth + 1), n.id, n.ty);
            for (k, v) in &n.props {
                line += &format!(" {k}={}", short(v));
            }
            for (k, v) in &n.style {
                line += &format!(" .{k}={v}");
            }
            for (bp, m) in &n.responsive {
                for (k, v) in m {
                    line += &format!(" @{bp}.{k}={v}");
                }
            }
            for (k, v) in &n.bindings {
                line += &format!(" {k}<-{v}");
            }
            for (k, v) in &n.events {
                line += &format!(" on {k}->{v}");
            }
            s += &line;
            s += "\n";
        });
    }
    s
}
