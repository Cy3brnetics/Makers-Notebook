//! Scene ops for the AI design tools, the same as `src/lib/design/ops.ts`.
//! Small models pick an op and its arguments; they never write geometry.

use crate::compile::literal;
use crate::doc::{BoolOp, Bounds, Design, Object, Origin, Source, Value};
use crate::math::{self, Aabb, Mat4, Vec3};

pub type R<T> = Result<T, String>;

pub fn axis_index(axis: &str) -> R<usize> {
    match axis {
        "x" | "X" => Ok(0),
        "y" | "Y" => Ok(1),
        "z" | "Z" => Ok(2),
        _ => Err(format!("axis must be x, y or z (got \"{axis}\")")),
    }
}

impl Design {
    pub fn next_id(&self, prefix: &str) -> String {
        let num_of = |id: &str| id.strip_prefix(prefix).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
        let max = self.objects.iter().map(|o| num_of(&o.id)).chain(self.joints.iter().map(|j| num_of(&j.id))).max().unwrap_or(0);
        format!("{prefix}{}", max + 1)
    }

    fn need(&self, id: &str) -> R<&Object> {
        self.get(id).ok_or_else(|| format!("no object with id \"{id}\"; design_read lists them"))
    }

    pub fn add(&mut self, mut o: Object) -> String {
        let id = self.next_id("o");
        o.id = id.clone();
        if o.parent.as_deref().is_some_and(|p| self.get(p).is_none()) {
            o.parent = None;
        }
        self.objects.push(o);
        id
    }

    pub fn ancestors(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = self.get(id).and_then(|o| o.parent.clone());
        while let Some(p) = cur {
            if p == id || out.contains(&p) {
                break;
            }
            cur = self.get(&p).and_then(|o| o.parent.clone());
            out.push(p);
        }
        out
    }

    pub fn children(&self, id: &str) -> Vec<String> {
        self.objects.iter().filter(|o| o.parent.as_deref() == Some(id)).map(|o| o.id.clone()).collect()
    }

    pub fn descendants(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = self.children(id);
        stack.reverse();
        while let Some(c) = stack.pop() {
            if out.contains(&c) || c == id {
                continue;
            }
            let mut kids = self.children(&c);
            kids.reverse();
            out.push(c);
            stack.extend(kids);
        }
        out
    }

    pub fn local_matrix(o: &Object) -> Mat4 {
        math::compose(o.transform.position, o.transform.rotation, o.transform.scale)
    }

    pub fn world_matrix(&self, id: &str) -> Mat4 {
        let Some(o) = self.get(id) else { return math::identity() };
        let mut m = Self::local_matrix(o);
        for a in self.ancestors(id) {
            if let Some(p) = self.get(&a) {
                m = math::multiply(&Self::local_matrix(p), &m);
            }
        }
        m
    }

    pub fn world_bounds(&self, id: &str) -> Aabb {
        let o = self.get(id);
        if matches!(o.map(|o| &o.source), Some(Source::Group { .. })) {
            let kids: Vec<Aabb> = self.children(id).iter().map(|c| self.world_bounds(c)).collect();
            if let Some(u) = Aabb::union(&kids) {
                return u;
            }
        }
        let m = self.world_matrix(id);
        if let Some(b) = o.and_then(|o| o.bounds) {
            return math::transform_box(&m, &Aabb { min: b.min, max: b.max });
        }
        let p = math::apply_point(&m, [0.0; 3]);
        Aabb { min: p, max: p }
    }

    /// Set any of position / rotation / scale (absolute), respecting locks.
    pub fn set_transform(&mut self, id: &str, position: Option<Vec3>, rotation: Option<Vec3>, scale: Option<Vec3>) -> R<Vec<&'static str>> {
        let o = self.get_mut(id).ok_or_else(|| format!("no object with id \"{id}\""))?;
        let mut skipped = Vec::new();
        if let Some(p) = position {
            if o.locked("move") {
                skipped.push("position (locked)");
            } else {
                o.transform.position = p;
            }
        }
        if let Some(r) = rotation {
            if o.locked("rotate") {
                skipped.push("rotation (locked)");
            } else {
                o.transform.rotation = r;
            }
        }
        if let Some(s) = scale {
            if o.locked("scale") {
                skipped.push("scale (locked)");
            } else if s.contains(&0.0) {
                return Err("scale must not be 0 on any axis".into());
            } else {
                o.transform.scale = s;
            }
        }
        Ok(skipped)
    }

    /// Move by a world-space delta, whatever groups the object is in.
    pub fn translate_world(&mut self, id: &str, delta: Vec3) -> R<bool> {
        let o = self.need(id)?;
        if o.locked("move") {
            return Ok(false);
        }
        let local = match o.parent.clone() {
            Some(p) => math::apply_dir(&math::invert(&self.world_matrix(&p)), delta),
            None => delta,
        };
        let o = self.get_mut(id).unwrap();
        for k in 0..3 {
            o.transform.position[k] += local[k];
        }
        Ok(true)
    }

    /// Remove objects with everything grouped under them (delete-locked ones stay).
    pub fn remove(&mut self, ids: &[String]) -> Vec<String> {
        let mut kill = Vec::new();
        for id in ids {
            let Some(o) = self.get(id) else { continue };
            let sub = self.descendants(id);
            if o.locked("delete") || sub.iter().any(|s| self.get(s).is_some_and(|x| x.locked("delete"))) {
                continue;
            }
            kill.push(id.clone());
            kill.extend(sub);
        }
        self.objects.retain(|o| !kill.contains(&o.id));
        self.joints.retain(|j| !kill.contains(&j.child) && !j.parent.as_ref().is_some_and(|p| kill.contains(p)));
        if let Some(a) = &mut self.animation {
            a.tracks.retain(|t| !kill.contains(&t.target));
        }
        kill
    }

    /// Re-parent keeping the world pose; cycles and non-group parents are refused.
    pub fn reparent(&mut self, id: &str, parent: Option<&str>) -> R<()> {
        self.need(id)?;
        if let Some(p) = parent {
            if p == id || self.ancestors(p).iter().any(|a| a == id) {
                return Err("that would put a group inside itself".into());
            }
            if !matches!(self.need(p)?.source, Source::Group { .. }) {
                return Err(format!("{p} is not a group"));
            }
        }
        let world = self.world_matrix(id);
        let pw = parent.map(|p| self.world_matrix(p)).unwrap_or_else(math::identity);
        let (pos, rot, scale) = math::decompose(&math::multiply(&math::invert(&pw), &world));
        let o = self.get_mut(id).unwrap();
        o.transform.position = pos;
        o.transform.rotation = rot;
        o.transform.scale = scale;
        o.parent = parent.map(str::to_string);
        Ok(())
    }

    /// Group (optionally as a boolean, base first) under a new identity group.
    pub fn group(&mut self, ids: &[String], name: Option<String>, op: Option<BoolOp>, origin: Origin) -> R<String> {
        if ids.is_empty() {
            return Err("give at least one object id".into());
        }
        for id in ids {
            self.need(id)?;
        }
        let parents: std::collections::BTreeSet<Option<String>> = ids.iter().map(|i| self.get(i).unwrap().parent.clone()).collect();
        let parent = if parents.len() == 1 { parents.into_iter().next().unwrap() } else { None };
        let first = ids.iter().filter_map(|i| self.objects.iter().position(|o| &o.id == i)).min().unwrap_or(self.objects.len());
        let mut g = Object::new("", Source::Group { op });
        g.name = name;
        g.parent = parent;
        g.origin = origin;
        let gid = self.next_id("o");
        g.id = gid.clone();
        self.objects.insert(first, g);
        for id in ids {
            self.reparent(id, Some(&gid))?;
        }
        // Children in the order given (the base of a difference first), right after the group.
        let kids: Vec<Object> = ids.iter().filter_map(|i| self.get(i).cloned()).collect();
        self.objects.retain(|o| !ids.contains(&o.id));
        let at = self.objects.iter().position(|o| o.id == gid).map(|p| p + 1).unwrap_or(self.objects.len());
        for (k, o) in kids.into_iter().enumerate() {
            self.objects.insert(at + k, o);
        }
        Ok(gid)
    }

    /// Copy an object with its children, offset in its parent's frame. Returns the new top id.
    pub fn duplicate(&mut self, id: &str, offset: Vec3) -> R<String> {
        let src = self.need(id)?.clone();
        let subs = self.descendants(id);
        let mut map = std::collections::HashMap::new();
        let mut top = src.clone();
        for k in 0..3 {
            top.transform.position[k] += offset[k];
        }
        let tid = self.add(top);
        map.insert(id.to_string(), tid.clone());
        for s in subs {
            let mut c = self.get(&s).unwrap().clone();
            c.parent = c.parent.as_ref().and_then(|p| map.get(p).cloned());
            let nid = self.add(c);
            map.insert(s, nid);
        }
        Ok(tid)
    }

    pub fn align(&mut self, ids: &[String], axis: usize, mode: &str) -> R<()> {
        let boxes: Vec<Aabb> = ids.iter().map(|i| self.need(i).map(|_| self.world_bounds(i))).collect::<R<_>>()?;
        let Some(all) = Aabb::union(&boxes) else { return Ok(()) };
        let pick = |b: &Aabb| match mode {
            "min" => Ok(b.min[axis]),
            "max" => Ok(b.max[axis]),
            "center" => Ok((b.min[axis] + b.max[axis]) / 2.0),
            m => Err(format!("mode must be min, center or max (got \"{m}\")")),
        };
        let target = pick(&all)?;
        for (i, id) in ids.iter().enumerate() {
            let mut d = [0.0; 3];
            d[axis] = target - pick(&boxes[i])?;
            self.translate_world(id, d)?;
        }
        Ok(())
    }

    pub fn distribute(&mut self, ids: &[String], axis: usize) -> R<()> {
        if ids.len() < 3 {
            return Err("distribute needs at least three objects".into());
        }
        let mut rows: Vec<(String, f64)> = ids.iter().map(|i| self.need(i).map(|_| (i.clone(), self.world_bounds(i).center()[axis]))).collect::<R<_>>()?;
        rows.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        let first = rows[0].1;
        let step = (rows[rows.len() - 1].1 - first) / (rows.len() - 1) as f64;
        for (i, (id, c)) in rows.iter().enumerate().take(rows.len() - 1).skip(1) {
            let mut d = [0.0; 3];
            d[axis] = first + step * i as f64 - c;
            self.translate_world(id, d)?;
        }
        Ok(())
    }

    pub fn array_linear(&mut self, id: &str, count: usize, step: Vec3) -> R<Vec<String>> {
        let n = count.clamp(1, 500);
        (1..n).map(|i| self.duplicate(id, [step[0] * i as f64, step[1] * i as f64, step[2] * i as f64])).collect()
    }

    pub fn array_polar(&mut self, id: &str, count: usize, center: Vec3, axis: Vec3, angle: f64) -> R<Vec<String>> {
        let n = count.clamp(1, 500);
        let step = if angle.abs() >= 360.0 { angle / n as f64 } else { angle / (n.max(2) - 1) as f64 };
        let mut out = Vec::new();
        for i in 1..n {
            let cid = self.duplicate(id, [0.0; 3])?;
            let rot = math::multiply(&math::translation(center), &math::multiply(&math::axis_angle(axis, step * i as f64), &math::translation([-center[0], -center[1], -center[2]])));
            let world = self.world_matrix(&cid);
            let pw = self.get(&cid).unwrap().parent.clone().map(|p| self.world_matrix(&p)).unwrap_or_else(math::identity);
            let (p, r, s) = math::decompose(&math::multiply(&math::invert(&pw), &math::multiply(&rot, &world)));
            let o = self.get_mut(&cid).unwrap();
            o.transform.position = p;
            o.transform.rotation = r;
            o.transform.scale = s;
            out.push(cid);
        }
        Ok(out)
    }

    /// Change one parameter: a primitive's, or a named argument of a library / module call.
    pub fn set_param(&mut self, id: &str, name: &str, value: Value) -> R<String> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            return Err("parameter names are letters, digits, _ and $".into());
        }
        let o = self.get_mut(id).ok_or_else(|| format!("no object with id \"{id}\""))?;
        match &mut o.source {
            Source::Primitive { params, .. } => {
                params.insert(name.to_string(), value);
                Ok(format!("{name} = {}", literal(params.get(name).unwrap())))
            }
            Source::Library { call, .. } | Source::File { call: Some(call), .. } => {
                *call = set_call_arg(call, name, &literal(&value)).ok_or("the part's call has no argument list")?;
                Ok(call.clone())
            }
            _ => Err("this object has no parameters (a group, or a file without a module call)".into()),
        }
    }

    pub fn set_bounds(&mut self, id: &str, b: Bounds) {
        if let Some(o) = self.get_mut(id) {
            o.bounds = Some(b);
        }
    }
}

fn split_call(call: &str) -> Option<(String, Vec<String>, String)> {
    let open = call.find('(')?;
    let bytes: Vec<char> = call.chars().collect();
    let open_c = call[..open].chars().count();
    let (mut depth, mut quote, mut start) = (0i32, false, open_c + 1);
    let mut args = Vec::new();
    let mut i = open_c;
    while i < bytes.len() {
        let c = bytes[i];
        if quote {
            if c == '\\' {
                i += 1;
            } else if c == '"' {
                quote = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => quote = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    let last: String = bytes[start..i].iter().collect::<String>().trim().to_string();
                    if !last.is_empty() {
                        args.push(last);
                    }
                    return Some((bytes[..open_c].iter().collect(), args, bytes[i + 1..].iter().collect()));
                }
            }
            ',' if depth == 1 => {
                args.push(bytes[start..i].iter().collect::<String>().trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn named(arg: &str, name: &str) -> bool {
    arg.strip_prefix(name).is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// Set (or add) a named argument in a module call.
pub fn set_call_arg(call: &str, name: &str, lit: &str) -> Option<String> {
    let (head, mut args, tail) = split_call(call)?;
    match args.iter().position(|a| named(a, name)) {
        Some(i) => {
            let eq = args[i].find('=').unwrap();
            args[i] = format!("{}={lit}", args[i][..eq].trim_end());
        }
        None => args.push(format!("{name}={lit}")),
    }
    Some(format!("{head}({}){tail}", args.join(", ")))
}

/// A named argument's text in a call.
pub fn call_arg(call: &str, name: &str) -> Option<String> {
    let (_, args, _) = split_call(call)?;
    args.iter().find(|a| named(a, name)).map(|a| a[a.find('=').unwrap() + 1..].trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Transform;

    fn cube_at(x: f64) -> Object {
        let mut o = Object::new("", Source::Primitive { shape: "cube".into(), params: Default::default() });
        o.transform = Transform { position: [x, 0., 0.], ..Default::default() };
        o.bounds = Some(Bounds { min: [0.; 3], max: [10.; 3] });
        o
    }

    fn three() -> Design {
        let mut d = Design::new("t");
        for x in [0., 30., 100.] {
            d.add(cube_at(x));
        }
        d
    }

    #[test]
    fn call_args() {
        assert_eq!(set_call_arg("screw(\"M3\", length=10)", "length", "12").unwrap(), "screw(\"M3\", length=12)");
        assert_eq!(set_call_arg("cuboid([5,5,5])", "rounding", "1").unwrap(), "cuboid([5,5,5], rounding=1)");
        assert_eq!(set_call_arg("f(a=g(1,2), b=[1,2])", "b", "3").unwrap(), "f(a=g(1,2), b=3)");
        assert_eq!(set_call_arg("thing()", "x", "1").unwrap(), "thing(x=1)");
        assert_eq!(call_arg("spur_gear(mod=1, teeth=12)", "teeth").as_deref(), Some("12"));
    }

    #[test]
    fn ids_align_distribute_arrays() {
        let mut d = three();
        assert_eq!(d.next_id("o"), "o4");
        let ids: Vec<String> = ["o1", "o2", "o3"].map(String::from).to_vec();
        d.align(&ids, 0, "max").unwrap();
        for id in &ids {
            assert!((d.world_bounds(id).max[0] - 110.).abs() < 1e-9);
        }
        let mut d = three();
        d.distribute(&ids, 0).unwrap();
        assert!((d.get("o2").unwrap().transform.position[0] - 50.).abs() < 1e-9);
        let lin = d.array_linear("o1", 4, [0., 15., 0.]).unwrap();
        assert_eq!(lin.len(), 3);
        assert_eq!(d.get(&lin[2]).unwrap().transform.position, [0., 45., 0.]);
        let mut d = three();
        d.set_transform("o1", Some([20., 0., 0.]), None, None).unwrap();
        let pol = d.array_polar("o1", 4, [0.; 3], [0., 0., 1.], 360.).unwrap();
        let p = d.get(&pol[0]).unwrap().transform.clone();
        assert!((p.position[1] - 20.).abs() < 1e-9 && p.position[0].abs() < 1e-9);
        assert!((p.rotation[2] - 90.).abs() < 1e-9);
    }

    #[test]
    fn group_boolean_remove_and_locks() {
        let mut d = three();
        let g = d.group(&["o2".into(), "o1".into()], None, Some(BoolOp::Difference), Origin::Ai).unwrap();
        let kids: Vec<&str> = d.objects.iter().filter(|o| o.parent.as_deref() == Some(g.as_str())).map(|o| o.id.as_str()).collect();
        assert_eq!(kids, ["o2", "o1"]);
        assert!(d.reparent(&g, Some("o1")).is_err());
        d.get_mut("o3").unwrap().locks = Some(crate::doc::Locks { r#move: true, delete: true, ..Default::default() });
        assert_eq!(d.set_transform("o3", Some([1., 1., 1.]), None, None).unwrap(), vec!["position (locked)"]);
        assert!(d.remove(&["o3".into()]).is_empty());
        let killed = d.remove(std::slice::from_ref(&g));
        assert_eq!(killed.len(), 3);
        assert_eq!(d.objects.len(), 1);
    }

    #[test]
    fn set_param_on_primitives_and_calls() {
        let mut d = three();
        d.set_param("o1", "size", Value::List(vec![1., 2., 3.])).unwrap();
        let id = d.add(Object::new("", Source::Library { lib: None, name: "s".into(), includes: vec![], call: "s(l=1)".into() }));
        assert_eq!(d.set_param(&id, "l", Value::Num(5.)).unwrap(), "s(l=5)");
        assert!(d.set_param(&id, "bad name", Value::Num(1.)).is_err());
    }
}
