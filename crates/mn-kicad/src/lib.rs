//! KiCad 6–9 `.kicad_pcb` / `.kicad_sch` reading, semantic diff and SVG
//! rendering. No `kicad-cli` needed: the S-expression files are parsed
//! directly and drawn as a simplified (but faithful in position) SVG.

mod diff;
pub mod hierarchy;
mod model;
mod pcb;
pub mod probe;
mod sch;
pub mod sexpr;
mod svg;

pub use diff::{diff, Change, Counts, Status, Summary};
pub use model::{DocKind, Item, Kind, Doc, Prim, Shape};
pub use svg::{render_diff, render_doc, Rendered, RenderOpts};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("S-expression syntax error at byte {0}: {1}")]
    Syntax(usize, &'static str),
    #[error("not a KiCad {0} file")]
    NotKicad(&'static str),
    #[error("unsupported file type: {0}")]
    Unsupported(String),
    #[error("file is not valid UTF-8")]
    Utf8,
}

/// Parse a KiCad file by its extension (`.kicad_pcb` or `.kicad_sch`).
pub fn parse_file(path: &str, bytes: &[u8]) -> Result<Doc, Error> {
    let src = std::str::from_utf8(bytes).map_err(|_| Error::Utf8)?;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".kicad_pcb") {
        pcb::parse_pcb(src)
    } else if lower.ends_with(".kicad_sch") {
        sch::parse_sch(src)
    } else {
        Err(Error::Unsupported(path.to_string()))
    }
}

pub fn is_kicad_path(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    l.ends_with(".kicad_pcb") || l.ends_with(".kicad_sch")
}
