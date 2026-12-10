//! SVG: sanitizer, DOM, inspection, safe DOM edits, optimizer, rendering,
//! conversion to OpenSCAD, and a small maker template library.

pub mod dom;
pub mod edit;
pub mod inspect;
pub mod optimize;
pub mod path;
pub mod render;
pub mod sanitize;
pub mod scad;
pub mod template;

use crate::ctx::Ctx;
use crate::load::{self, Kind};

pub use sanitize::{clean as sanitize_svg, sanitize_str};

/// Read a project SVG, parse and sanitize it.
pub fn load_svg(ctx: &Ctx, rel: &str) -> Result<(String, dom::Doc, Vec<String>), String> {
    let (norm, bytes) = ctx.read_input(rel)?;
    if load::sniff(&bytes) != Kind::Svg {
        return Err(format!("{norm} is not an SVG"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| format!("{norm} is not UTF-8 text"))?;
    let (doc, report) = sanitize_str(text).map_err(|e| format!("{norm}: {e}"))?;
    Ok((norm, doc, report))
}

/// Output path must end in `.svg`.
pub fn check_svg_out(rel: &str) -> Result<(), String> {
    if rel.to_ascii_lowercase().ends_with(".svg") {
        Ok(())
    } else {
        Err(format!("output {rel:?} must end in .svg"))
    }
}
