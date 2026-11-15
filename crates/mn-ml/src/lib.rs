//! TinyML studio (Phase 10, §3.29). A dataset is a folder:
//! `datasets/<name>/meta.json` plus `<label>/<sample>.csv` files, one row
//! per time step and one column per sensor channel. Features are computed
//! the same way in Rust and in the exported C, so the model behaves the same
//! on the microcontroller.

pub mod dataset;
pub mod export;
pub mod features;
pub mod model;
