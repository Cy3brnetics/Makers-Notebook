//! Parametric CAD support (roadmap §3.12, Phase 7): OpenSCAD customizer
//! parameters, include/use dependency collection, mesh readers (STL, OBJ,
//! 3MF), 3MF export with metadata, and G-code toolpaths with a print-volume
//! check. Rendering itself happens in the OpenSCAD engine (ADR 0005).

pub mod boxlib;
pub mod customizer;
pub mod deps;
pub mod gcode;
pub mod mesh;
pub mod meshdiff;
pub mod symbols;

#[derive(Debug, thiserror::Error)]
pub enum CadError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Parse(String),
}

pub type Result<T> = std::result::Result<T, CadError>;
