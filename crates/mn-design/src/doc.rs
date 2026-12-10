//! The `*.design.json` schema (same as `src/lib/design/doc.ts`).

use crate::math::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FORMAT: &str = "blade-design";
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<f64>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoolOp {
    Union,
    Difference,
    Intersection,
}

impl BoolOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BoolOp::Union => "union",
            BoolOp::Difference => "difference",
            BoolOp::Intersection => "intersection",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    Library {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lib: Option<String>,
        name: String,
        includes: Vec<String>,
        call: String,
    },
    Primitive {
        shape: String,
        #[serde(default)]
        params: BTreeMap<String, Value>,
    },
    File {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call: Option<String>,
        /// Customizer values that override the file's top-level variables (only without `call`).
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        params: BTreeMap<String, Value>,
    },
    Group {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        op: Option<BoolOp>,
    },
}

pub const PRIMITIVES: &[&str] = &["cube", "sphere", "cylinder", "cone", "torus"];

fn zero() -> Vec3 {
    [0.0; 3]
}
fn one() -> Vec3 {
    [1.0; 3]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    #[serde(default = "zero")]
    pub position: Vec3,
    #[serde(default = "zero")]
    pub rotation: Vec3,
    #[serde(default = "one")]
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self { position: zero(), rotation: zero(), scale: one() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Locks {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub r#move: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rotate: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scale: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    #[default]
    Manual,
    Ai,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: String,
    pub source: Source,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locks: Option<Locks>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
}

impl Object {
    pub fn new(id: &str, source: Source) -> Self {
        Self { id: id.into(), source, transform: Transform::default(), origin: Origin::Manual, name: None, color: None, parent: None, by: None, locks: None, hidden: false, bounds: None }
    }
    pub fn locked(&self, what: &str) -> bool {
        self.locks.as_ref().is_some_and(|l| match what {
            "move" => l.r#move,
            "rotate" => l.rotate,
            "scale" => l.scale,
            "delete" => l.delete,
            _ => false,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointKind {
    Revolute,
    Prismatic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub id: String,
    pub kind: JointKind,
    pub child: String,
    #[serde(default = "zero")]
    pub origin: Vec3,
    #[serde(default = "z_axis")]
    pub axis: Vec3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

fn z_axis() -> Vec3 {
    [0., 0., 1.]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub t: f64,
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub target: String,
    pub property: String,
    pub keys: Vec<Key>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraKey {
    pub t: f64,
    pub position: Vec3,
    pub target: Vec3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Coupling {
    Gear { driver: String, driven: String, ratio: f64 },
    Screw { driver: String, driven: String, pitch: f64 },
}

impl Coupling {
    pub fn driven(&self) -> &str {
        match self {
            Coupling::Gear { driven, .. } | Coupling::Screw { driven, .. } => driven,
        }
    }
}

fn fps() -> u32 {
    30
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    pub duration: f64,
    #[serde(default = "fps")]
    pub fps: u32,
    #[serde(default = "yes")]
    pub r#loop: bool,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<Vec<CameraKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub couplings: Option<Vec<Coupling>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub size: f64,
    pub angle: f64,
    pub snap: bool,
    pub faces: bool,
}

impl Default for Grid {
    fn default() -> Self {
        Self { size: 1.0, angle: 15.0, snap: true, faces: true }
    }
}

fn units() -> String {
    "mm".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Design {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default = "units")]
    pub units: String,
    #[serde(default)]
    pub grid: Grid,
    #[serde(default)]
    pub objects: Vec<Object>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<Joint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<Animation>,
}

impl Design {
    pub fn new(name: &str) -> Self {
        Self { format: FORMAT.into(), version: VERSION, name: name.into(), units: units(), grid: Grid::default(), objects: Vec::new(), joints: Vec::new(), animation: None }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let d: Design = serde_json::from_str(text).map_err(|e| format!("not a design file: {e}"))?;
        if d.format != FORMAT {
            return Err(format!("format: expected \"{FORMAT}\""));
        }
        if d.version > VERSION {
            return Err(format!("version: this app reads version {VERSION}"));
        }
        d.validate()?;
        Ok(d)
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = std::collections::BTreeSet::new();
        for (i, o) in self.objects.iter().enumerate() {
            if o.id.is_empty() || o.id.len() > 40 || !o.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                return Err(format!("objects[{i}].id: letters, digits, - and _ only"));
            }
            if !ids.insert(o.id.clone()) {
                return Err(format!("objects: duplicate id {}", o.id));
            }
            if let Source::Primitive { shape, .. } = &o.source {
                if !PRIMITIVES.contains(&shape.as_str()) {
                    return Err(format!("objects[{i}].source.shape: one of {}", PRIMITIVES.join(", ")));
                }
            }
            if let Some(c) = &o.color {
                if c.len() != 7 || !c.starts_with('#') || !c[1..].chars().all(|x| x.is_ascii_hexdigit()) {
                    return Err(format!("objects[{i}].color: a #rrggbb colour"));
                }
            }
        }
        Ok(())
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    pub fn get(&self, id: &str) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }
}

/// `cad/robot.design.json` → `cad/robot.scad`
pub fn scad_path_for(design: &str) -> Option<String> {
    let lower = design.to_ascii_lowercase();
    lower.ends_with(".design.json").then(|| format!("{}.scad", &design[..design.len() - ".design.json".len()]))
}
