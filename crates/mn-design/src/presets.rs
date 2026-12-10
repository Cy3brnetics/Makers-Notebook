//! Motion presets for the AI tools, the same as `src/lib/design/presets.ts`.

use crate::doc::{Animation, CameraKey, Coupling, Design, Joint, JointKind, Key, Source, Track, Value};
use crate::math::{self, Aabb, Vec3};
use crate::ops::{call_arg, R};

pub const PRESETS: &[&str] = &["explode", "turntable", "rotate", "slide", "gear_pair", "belt_drive", "hinge"];

fn anim(d: &mut Design, duration: f64) -> &mut Animation {
    let a = d.animation.get_or_insert_with(|| Animation { duration, fps: 30, r#loop: true, tracks: Vec::new(), camera: None, couplings: None });
    a.duration = a.duration.max(duration);
    a
}

fn set_track(a: &mut Animation, t: Track) {
    a.tracks.retain(|x| !(x.target == t.target && x.property == t.property));
    a.tracks.push(t);
}

fn key(t: f64, value: Value, ease: Option<&str>) -> Key {
    Key { t, value, ease: ease.map(str::to_string) }
}

fn add_joint(d: &mut Design, mut j: Joint) -> String {
    let id = d.next_id("j");
    j.id = id.clone();
    let child = j.child.clone();
    d.joints.retain(|x| x.child != child);
    d.joints.push(j);
    id
}

fn joint(kind: JointKind, child: &str, origin: Vec3, axis: Vec3) -> Joint {
    Joint { id: String::new(), kind, child: child.into(), origin, axis, parent: None, min: None, max: None, value: None }
}

fn world_pos(d: &Design, id: &str) -> Vec3 {
    math::apply_point(&d.world_matrix(id), [0.0; 3])
}

fn need(d: &Design, id: &str) -> R<()> {
    d.get(id).map(|_| ()).ok_or_else(|| format!("no object with id \"{id}\""))
}

fn spin(a: &mut Animation, joint: &str, degrees: f64, dur: f64) {
    set_track(a, Track { target: format!("joint:{joint}"), property: "value".into(), keys: vec![key(0.0, Value::Num(0.0), None), key(dur, Value::Num(degrees), Some("linear"))] });
}

pub fn explode(d: &mut Design, ids: &[String], factor: f64, duration: f64, mode: &str) -> R<usize> {
    let ids: Vec<String> = if ids.is_empty() { d.objects.iter().filter(|o| o.parent.is_none()).map(|o| o.id.clone()).collect() } else { ids.to_vec() };
    for id in &ids {
        need(d, id)?;
    }
    let boxes: Vec<Aabb> = ids.iter().map(|i| d.world_bounds(i)).collect();
    let Some(all) = Aabb::union(&boxes) else { return Ok(0) };
    let c = all.center();
    let mut tracks = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let o = d.get(id).unwrap();
        let bc = boxes[i].center();
        let off = [(bc[0] - c[0]) * factor, (bc[1] - c[1]) * factor, (bc[2] - c[2]) * factor];
        let local = match &o.parent {
            Some(p) => math::apply_dir(&math::invert(&d.world_matrix(p)), off),
            None => off,
        };
        let rest = o.transform.position;
        let out = vec![rest[0] + local[0], rest[1] + local[1], rest[2] + local[2]];
        let r = Value::List(rest.to_vec());
        let e = Value::List(out);
        let keys = match mode {
            "explode" => vec![key(0.0, r, None), key(duration, e, Some("ease-in-out"))],
            "assemble" => vec![key(0.0, e, None), key(duration, r, Some("ease-in-out"))],
            _ => vec![key(0.0, r.clone(), None), key(duration / 2.0, e, Some("ease-in-out")), key(duration, r, Some("ease-in-out"))],
        };
        tracks.push(Track { target: id.clone(), property: "position".into(), keys });
    }
    let n = tracks.len();
    let a = anim(d, duration);
    for t in tracks {
        set_track(a, t);
    }
    Ok(n)
}

pub fn turntable(d: &mut Design, duration: f64, turns: f64) {
    let boxes: Vec<Aabb> = d.objects.iter().map(|o| d.world_bounds(&o.id)).collect();
    let all = Aabb::union(&boxes);
    let c = all.map(|b| b.center()).unwrap_or([0.0; 3]);
    let diag = all.map(|b| ((b.max[0] - b.min[0]).powi(2) + (b.max[1] - b.min[1]).powi(2) + (b.max[2] - b.min[2]).powi(2)).sqrt()).unwrap_or(100.0);
    let r = (diag * 1.6).max(20.0);
    let h = r * 0.5;
    let steps = ((36.0 * turns).round() as usize).max(4);
    let a = anim(d, duration);
    a.camera = Some(
        (0..=steps)
            .map(|i| {
                let ang = i as f64 / steps as f64 * turns * std::f64::consts::TAU;
                CameraKey { t: i as f64 / steps as f64 * duration, position: [c[0] + r * ang.cos(), c[1] + r * ang.sin(), c[2] + h], target: c, ease: (i > 0).then(|| "linear".into()) }
            })
            .collect(),
    );
}

pub fn rotate(d: &mut Design, id: &str, axis: Vec3, pivot: Option<Vec3>, turns: f64, duration: f64) -> R<String> {
    need(d, id)?;
    let j = add_joint(d, joint(JointKind::Revolute, id, pivot.unwrap_or_else(|| world_pos(d, id)), axis));
    spin(anim(d, duration), &j, 360.0 * turns, duration);
    Ok(j)
}

pub fn slide(d: &mut Design, id: &str, axis: Vec3, distance: f64, duration: f64) -> R<String> {
    need(d, id)?;
    let mut jt = joint(JointKind::Prismatic, id, world_pos(d, id), axis);
    jt.min = Some(distance.min(0.0));
    jt.max = Some(distance.max(0.0));
    let j = add_joint(d, jt);
    let a = anim(d, duration);
    set_track(
        a,
        Track {
            target: format!("joint:{j}"),
            property: "value".into(),
            keys: vec![key(0.0, Value::Num(0.0), None), key(duration / 2.0, Value::Num(distance), Some("ease-in-out")), key(duration, Value::Num(0.0), Some("ease-in-out"))],
        },
    );
    Ok(j)
}

/// Tooth count from a gear part's call (`teeth=`, `number_of_teeth=`, `num_teeth=` or `z=`).
pub fn teeth_of(d: &Design, id: &str) -> Option<f64> {
    let (name, call) = match &d.get(id)?.source {
        Source::Library { name, call, .. } => (name.clone(), call.clone()),
        Source::File { call: Some(call), .. } => (String::from("gear"), call.clone()),
        _ => return None,
    };
    let hay = format!("{name}{call}").to_ascii_lowercase();
    if !["gear", "sprocket", "pinion", "rack"].iter().any(|k| hay.contains(k)) {
        return None;
    }
    ["teeth", "number_of_teeth", "num_teeth", "z"].iter().find_map(|k| call_arg(&call, k).and_then(|v| v.parse::<f64>().ok()).filter(|n| *n > 0.0))
}

pub fn gear_pair(d: &mut Design, driver: &str, driven: &str, ratio: Option<f64>, turns: f64, duration: f64, axis: Vec3) -> R<(String, String, f64)> {
    need(d, driver)?;
    need(d, driven)?;
    let ratio = ratio.unwrap_or_else(|| match (teeth_of(d, driver), teeth_of(d, driven)) {
        (Some(a), Some(b)) => -a / b,
        _ => -1.0,
    });
    let a = add_joint(d, joint(JointKind::Revolute, driver, world_pos(d, driver), axis));
    let b = add_joint(d, joint(JointKind::Revolute, driven, world_pos(d, driven), axis));
    let an = anim(d, duration);
    spin(an, &a, 360.0 * turns, duration);
    let cs = an.couplings.get_or_insert_with(Vec::new);
    cs.retain(|c| c.driven() != b);
    cs.push(Coupling::Gear { driver: a.clone(), driven: b.clone(), ratio });
    Ok((a, b, ratio))
}

pub fn belt_drive(d: &mut Design, screw: &str, carriage: &str, pitch: f64, axis: Vec3, turns: f64, duration: f64) -> R<(String, String)> {
    need(d, screw)?;
    need(d, carriage)?;
    if pitch <= 0.0 {
        return Err("pitch is the travel per turn in mm and must be above 0".into());
    }
    let a = add_joint(d, joint(JointKind::Revolute, screw, world_pos(d, screw), axis));
    let b = add_joint(d, joint(JointKind::Prismatic, carriage, world_pos(d, carriage), axis));
    let an = anim(d, duration);
    spin(an, &a, 360.0 * turns, duration);
    let cs = an.couplings.get_or_insert_with(Vec::new);
    cs.retain(|c| c.driven() != b);
    cs.push(Coupling::Screw { driver: a.clone(), driven: b.clone(), pitch });
    Ok((a, b))
}

pub fn hinge(d: &mut Design, id: &str, pivot: Option<Vec3>, axis: Vec3, angle: f64, duration: f64) -> R<String> {
    need(d, id)?;
    let mut jt = joint(JointKind::Revolute, id, pivot.unwrap_or_else(|| world_pos(d, id)), axis);
    jt.min = Some(angle.min(0.0));
    jt.max = Some(angle.max(0.0));
    let j = add_joint(d, jt);
    set_track(
        anim(d, duration),
        Track {
            target: format!("joint:{j}"),
            property: "value".into(),
            keys: vec![key(0.0, Value::Num(0.0), None), key(duration / 2.0, Value::Num(angle), Some("ease-in-out")), key(duration, Value::Num(0.0), Some("ease-in-out"))],
        },
    );
    Ok(j)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Bounds, Object, Transform};

    fn two() -> Design {
        let mut d = Design::new("a");
        for x in [-20., 20.] {
            let mut o = Object::new("", Source::Primitive { shape: "cube".into(), params: Default::default() });
            o.transform = Transform { position: [x, 0., 0.], ..Default::default() };
            o.bounds = Some(Bounds { min: [-5.; 3], max: [5.; 3] });
            d.add(o);
        }
        d
    }

    #[test]
    fn explode_turntable_and_joints() {
        let mut d = two();
        assert_eq!(explode(&mut d, &[], 1.0, 2.0, "both").unwrap(), 2);
        let t = &d.animation.as_ref().unwrap().tracks[0];
        assert_eq!(t.keys[1].value, Value::List(vec![-40., 0., 0.]));
        turntable(&mut d, 4.0, 1.0);
        assert_eq!(d.animation.as_ref().unwrap().camera.as_ref().unwrap().len(), 37);
        let j = hinge(&mut d, "o2", Some([15., 0., 5.]), [0., 1., 0.], 110.0, 2.0).unwrap();
        let jj = d.joints.iter().find(|x| x.id == j).unwrap();
        assert_eq!((jj.min, jj.max), (Some(0.0), Some(110.0)));
        // A second joint on the same child replaces the first.
        rotate(&mut d, "o2", [0., 0., 1.], None, 1.0, 4.0).unwrap();
        assert_eq!(d.joints.iter().filter(|x| x.child == "o2").count(), 1);
        assert!(rotate(&mut d, "nope", [0., 0., 1.], None, 1.0, 4.0).is_err());
    }

    #[test]
    fn gears_mesh_from_tooth_counts_and_screws_need_a_pitch() {
        let mut d = Design::new("g");
        for t in [10, 30] {
            d.add(Object::new("", Source::Library { lib: None, name: "spur_gear".into(), includes: vec![], call: format!("spur_gear(mod=1, teeth={t})") }));
        }
        let (_, _, ratio) = gear_pair(&mut d, "o1", "o2", None, 1.0, 4.0, [0., 0., 1.]).unwrap();
        assert!((ratio + 1.0 / 3.0).abs() < 1e-12);
        assert!(belt_drive(&mut d, "o1", "o2", 0.0, [1., 0., 0.], 1.0, 4.0).is_err());
        let (a, b) = belt_drive(&mut d, "o1", "o2", 8.0, [1., 0., 0.], 1.0, 4.0).unwrap();
        assert!(d.animation.unwrap().couplings.unwrap().iter().any(|c| matches!(c, Coupling::Screw { driver, driven, pitch } if *driver == a && *driven == b && *pitch == 8.0)));
    }
}

/// Rust-written documents must read and compile the same in the TypeScript
/// workspace: this writes `ai-ops.design.json` / `.scad` (with MN_BLESS=1) and
/// otherwise checks them; `src/lib/design/compile.test.ts` compiles the same
/// JSON and must get the same `.scad`.
#[cfg(test)]
mod cross {
    use super::*;
    use crate::doc::{BoolOp, Bounds, Object, Origin, Transform};

    fn build() -> Design {
        let mut d = Design::new("AI ops");
        let mut plate = Object::new("", Source::Primitive { shape: "cube".into(), params: [("size".to_string(), Value::List(vec![60., 40., 3.]))].into_iter().collect() });
        plate.bounds = Some(Bounds { min: [0.; 3], max: [60., 40., 3.] });
        d.add(plate);
        let mut gear = Object::new("", Source::Library { lib: Some("BOSL2".into()), name: "spur_gear".into(), includes: vec!["include <BOSL2/std.scad>".into(), "include <BOSL2/gears.scad>".into()], call: "spur_gear(mod=1, teeth=12, thickness=4)".into() });
        gear.origin = Origin::Ai;
        gear.by = Some("blade-test".into());
        gear.transform = Transform { position: [15., 20., 3.], ..Default::default() };
        let g1 = d.add(gear.clone());
        gear.transform.position = [35., 20., 3.];
        let g2 = d.add(gear);
        d.set_param(&g2, "teeth", Value::Num(24.)).unwrap();
        let mut hole = Object::new("", Source::Primitive { shape: "cylinder".into(), params: [("h".to_string(), Value::Num(10.)), ("r".to_string(), Value::Num(1.6))].into_iter().collect() });
        hole.transform.position = [5., 5., -1.];
        let h = d.add(hole);
        d.group(&["o1".into(), h.clone()], Some("Plate with hole".into()), Some(BoolOp::Difference), Origin::Ai).unwrap();
        d.array_linear(&h, 2, [50., 0., 0.]).unwrap();
        gear_pair(&mut d, &g1, &g2, None, 2.0, 4.0, [0., 0., 1.]).unwrap();
        d
    }

    #[test]
    fn rust_written_designs_match_the_fixture() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/design");
        let d = build();
        let (json, scad) = (d.to_text(), crate::compile(&d));
        if std::env::var("MN_BLESS").is_ok() {
            std::fs::write(dir.join("ai-ops.design.json"), &json).unwrap();
            std::fs::write(dir.join("ai-ops.scad"), &scad).unwrap();
        }
        assert_eq!(std::fs::read_to_string(dir.join("ai-ops.design.json")).unwrap(), json);
        assert_eq!(std::fs::read_to_string(dir.join("ai-ops.scad")).unwrap(), scad);
    }
}
