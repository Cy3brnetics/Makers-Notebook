//! BLADE design documents (`*.design.json`), the source of truth for the
//! drag-and-drop CAD workspace (docs/cad-design.md).
//!
//! - [`doc`]: the schema, shared with `src/lib/design/doc.ts`.
//! - [`compile`]: the deterministic OpenSCAD compiler; byte-identical to the
//!   TypeScript one (both are tested against `tests/fixtures/design/`).
//! - [`ops`]: scene ops (add, move, group, align, array, booleans, params).
//! - [`presets`]: motion presets (explode, turntable, gears, lead screws, hinges).
//!
//! The AI design tools in `src-tauri/src/aitools.rs` are thin wrappers over
//! these, so a small model picks an op instead of writing geometry.

pub mod compile;
pub mod doc;
pub mod math;
pub mod ops;
pub mod presets;

pub use compile::{compile, is_generated, GENERATED_HEADER};
pub use doc::{scad_path_for, Design, Object, Origin, Source, Value};
