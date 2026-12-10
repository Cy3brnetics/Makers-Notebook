//! Entry points for the app's commands and AI tools, so the Tauri layer
//! stays a thin wrapper (see docs/circuits.md for the registration table).

use crate::library::{library, Category, PinType};
use crate::router::{Progress, RouteOptions, RouteReport};
use crate::{store, views, Circuit, Issue, Origin, OriginSummary, View};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

/// Everything a circuit column shows, recomputed after each change.
#[derive(Debug, Clone, Serialize)]
pub struct Bundle {
    pub path: String,
    pub circuit: Circuit,
    pub breadboard: views::BreadboardModel,
    pub schematic: views::SchematicModel,
    pub pcb: views::PcbModel,
    pub erc: Vec<Issue>,
    pub drc: Vec<Issue>,
    pub origins: OriginSummary,
    pub nets: Vec<crate::netlist::Net>,
}

pub fn bundle(path: &str, c: &Circuit) -> Bundle {
    let n = c.netlist();
    Bundle {
        path: path.into(),
        breadboard: views::breadboard_with(c, &n),
        schematic: views::schematic(c),
        pcb: views::pcb(c),
        erc: crate::erc::check_with(c, &n),
        drc: if c.pcb.board.is_some() {
            c.drc()
        } else {
            vec![]
        },
        origins: c.origin_summary(),
        nets: n.nets.clone(),
        circuit: c.clone(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogPin {
    pub num: String,
    pub name: String,
    pub kind: PinType,
    pub bb: Option<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub category_label: String,
    pub prefix: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub default_value: String,
    pub breadboard_friendly: bool,
    pub pins: Vec<CatalogPin>,
    /// Breadboard body at rotation 0 with pin 1 at (0, 0), for drag ghosts.
    pub body: Vec<views::Shape>,
    pub source: String,
}

/// The palette: every visible part, by category then name.
pub fn catalog() -> Vec<CatalogEntry> {
    let mut v: Vec<CatalogEntry> = library()
        .all()
        .filter(|p| !p.hidden)
        .map(|p| {
            let mut c = Circuit::new("ghost");
            c.parts.push(crate::model::Part {
                reference: p.prefix.clone(),
                part: p.id.clone(),
                value: p.default_value.clone(),
                origin: Origin::tool("palette"),
                edited: None,
                bb: Some(crate::model::BbPlace {
                    x: 0.0,
                    y: 0.0,
                    rot: 0,
                    span: p.bb.stretch.as_ref().map(|s| s.default),
                }),
                sch: None,
                pcb: None,
                props: Default::default(),
            });
            CatalogEntry {
                id: p.id.clone(),
                name: p.name.clone(),
                category: p.category,
                category_label: p.category.label().into(),
                prefix: p.prefix.clone(),
                description: p.description.clone(),
                keywords: p.keywords.clone(),
                default_value: p.default_value.clone(),
                breadboard_friendly: p.breadboard_friendly,
                pins: p
                    .pins
                    .iter()
                    .map(|x| CatalogPin {
                        num: x.num.clone(),
                        name: x.name.clone(),
                        kind: x.kind,
                        bb: x.bb,
                    })
                    .collect(),
                body: views::bb_body(&c, &c.parts[0]),
                source: p.source.clone(),
            }
        })
        .collect();
    v.sort_by(|a, b| a.category.cmp(&b.category).then(a.name.cmp(&b.name)));
    v
}

/// Ops from the UI or an AI tool on a file: locked load → apply → save.
pub fn apply_file(
    root: &Path,
    path: &str,
    ops: Vec<Value>,
    actor: &Origin,
) -> Result<(Bundle, crate::ApplyReport), String> {
    let (c, rep) = store::apply_to_file(root, path, ops, actor)?;
    Ok((bundle(path, &c), rep))
}

/// Autoroute a file's board with progress (return false from `progress` to cancel).
pub fn autoroute_file(
    root: &Path,
    path: &str,
    passes: Option<u32>,
    progress: &mut dyn FnMut(&Progress) -> bool,
) -> Result<(Bundle, RouteReport), String> {
    let (c, rep) = store::update(root, path, |c| {
        let mut o = RouteOptions::default();
        if let Some(p) = passes {
            o.passes = p.clamp(1, 20);
        }
        crate::router::autoroute(c, &o, progress)
    })?;
    Ok((bundle(path, &c), rep))
}

/// Export kinds for [`export_file`].
pub const EXPORT_KINDS: [&str; 10] = [
    "kicad", "gerbers", "pnp", "bom", "dsn", "svg", "png", "wiring", "netlist", "all",
];

/// Write exports next to the circuit (or into `out_dir`), returning project-relative paths.
pub fn export_file(
    root: &Path,
    path: &str,
    kind: &str,
    out_dir: Option<&str>,
) -> Result<Vec<String>, String> {
    let c = store::load(root, path)?;
    let stem = path.trim_end_matches(store::EXT);
    let base = path.rsplit_once('/').map(|x| x.0).unwrap_or("");
    let name = stem.rsplit('/').next().unwrap_or(stem).to_string();
    let dir = out_dir.map(str::to_string).unwrap_or_else(|| {
        if base.is_empty() {
            format!("{name}-export")
        } else {
            format!("{base}/{name}-export")
        }
    });
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let all = kind == "all";
    if !EXPORT_KINDS.contains(&kind) {
        return Err(format!(
            "unknown export \"{kind}\" (one of {})",
            EXPORT_KINDS.join(", ")
        ));
    }
    if all || kind == "kicad" {
        files.push((
            format!("{name}.kicad_sch"),
            crate::export::kicad_sch(&c).into_bytes(),
        ));
        files.push((
            format!("{name}.kicad_pcb"),
            crate::export::kicad_pcb(&c).into_bytes(),
        ));
    }
    if all || kind == "kicad" || kind == "netlist" {
        files.push((
            format!("{name}.net"),
            crate::export::kicad_netlist(&c).into_bytes(),
        ));
    }
    if (all || kind == "gerbers") && c.pcb.board.is_some() {
        for (n, body) in crate::export::gerbers(&c) {
            files.push((format!("gerbers/{n}"), body.into_bytes()));
        }
    }
    if all || kind == "pnp" {
        files.push((
            format!("{name}-pos.csv"),
            crate::export::pick_and_place_csv(&c).into_bytes(),
        ));
    }
    if all || kind == "bom" {
        files.push((
            format!("{name}-bom.csv"),
            crate::export::bom_csv(&c).into_bytes(),
        ));
        files.push((
            format!("{name}-bom.md"),
            crate::export::bom_markdown(&c).into_bytes(),
        ));
    }
    if all || kind == "dsn" {
        files.push((
            format!("{name}.dsn"),
            crate::export::specctra_dsn(&c).into_bytes(),
        ));
    }
    for (v, tag) in [
        (View::Breadboard, "breadboard"),
        (View::Schematic, "schematic"),
        (View::Pcb, "pcb"),
    ] {
        if all || kind == "svg" {
            files.push((
                format!("{name}-{tag}.svg"),
                crate::export::svg(&c, v).into_bytes(),
            ));
        }
        if kind == "png" || all {
            files.push((
                format!("{name}-{tag}.png"),
                crate::export::png(&c, v, if v == View::Breadboard { 12.0 } else { 6.0 }),
            ));
        }
    }
    if all || kind == "wiring" {
        files.push((
            format!("{name}-wiring.md"),
            crate::export::wiring_markdown(&c).into_bytes(),
        ));
    }
    let mut out = Vec::new();
    for (rel, bytes) in files {
        let p = format!("{dir}/{rel}");
        let full = mn_project::resolve(root, &p)?;
        if let Some(d) = full.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        mn_project::atomic_write(&full, &bytes).map_err(|e| format!("{p}: {e}"))?;
        out.push(p);
    }
    Ok(out)
}

/// Import a KiCad `.net` into a new circuit file and build it on a breadboard.
pub fn import_netlist(
    root: &Path,
    net_path: &str,
    out: &str,
    actor: &Origin,
) -> Result<Bundle, String> {
    let text = std::fs::read_to_string(mn_project::resolve(root, net_path)?)
        .map_err(|e| format!("{net_path}: {e}"))?;
    let net = crate::import::kicad_netlist(&text)?;
    let name = out
        .rsplit('/')
        .next()
        .unwrap_or(out)
        .trim_end_matches(store::EXT);
    let mut c = crate::import::to_circuit(name, &net, actor).map_err(|e| e.to_string())?;
    crate::autobb::run(&mut c, None, &Origin::tool("auto-breadboard"))
        .map_err(|e| e.to_string())?;
    store::save(root, out, &c)?;
    Ok(bundle(out, &c))
}

/// Open a circuit file.
pub fn load(root: &Path, path: &str) -> Result<Bundle, String> {
    Ok(bundle(path, &store::load(root, path)?))
}

/// Create an empty circuit file.
pub fn create(root: &Path, path: &str, name: &str) -> Result<Bundle, String> {
    Ok(bundle(path, &store::create(root, path, name)?))
}

/// Put back an earlier version (UI undo). Only for the app's own UI: the
/// document is taken as is, origins included; AI tools never get this.
pub fn restore(root: &Path, path: &str, json: &str) -> Result<Bundle, String> {
    let next = Circuit::from_json(json)?;
    let (c, _) = store::update(root, path, |c| {
        let rev = c.rev;
        *c = next;
        c.rev = rev;
    })?;
    Ok(bundle(path, &c))
}
