//! Deterministic image and SVG tooling for AI models (and people).
//!
//! The code does the seeing, measuring and editing; a model only picks an
//! operation and its numbers. Every tool is a plain function
//! `fn(&Ctx, &Value) -> Result<Value, String>` with a [`ToolDesc`] (name,
//! description, JSON schema, safety class, group `"image"`), listed by
//! [`tools`]. The gateway registers them; nothing here depends on `mn-mcp`.
//!
//! Safety rules that hold for every tool:
//!
//! - Paths are project-relative, pass [`mn_privacy::Policy`] (including the
//!   symlink-aware [`Policy::resolve`](mn_privacy::Policy::resolve)), may not
//!   have a component starting with `-`, and never touch `.git`,
//!   `.maker/ai`, `.maker/keys` or `.env*`.
//! - Inputs are capped (file size, decoded pixels) and their format is
//!   sniffed from magic bytes, never trusted from the extension.
//! - External programs are optional, found on `PATH` at run time, started
//!   without a shell from a fixed argv in a private job directory, with a
//!   minimal environment and a kill-on-expiry timeout. ImageMagick runs
//!   under a strict private `policy.xml` ([`exec::MAGICK_POLICY`]).
//! - SVG is sanitized ([`svg::sanitize`]) before any parse, render or edit,
//!   and again before it is written.
//! - Writes go to policy-checked project paths, never overwrite without
//!   `overwrite: true`, and report the previous bytes to [`Ctx::on_write`]
//!   (or keep a `.orig` copy when no hook is installed).
//! - Text found inside images (EXIF comments, SVG text, QR payloads, OCR) is
//!   returned only in `untrusted_text`, so the caller can screen it before a
//!   model reads it.

pub mod color;
pub mod ctx;
pub mod draw;
pub mod edit;
pub mod exec;
pub mod exif;
pub mod load;
pub mod see;
pub mod svg;
mod tools;

pub use ctx::{Ctx, Limits, WriteEvent};
pub use tools::{call, tools, Handler, Safety, ToolDesc};

#[cfg(test)]
mod tests;
