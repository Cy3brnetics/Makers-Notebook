//! Wolfi containers for vibe-coded projects, and a sandbox for AI-written code.
//!
//! - [`templates`]: hard-coded, hardened Wolfi Dockerfiles (plus apko/melange
//!   variants where those are the cleaner path) rendered deterministically
//!   from typed params. Multi-stage: a Wolfi `-dev`-style build stage, then
//!   `cgr.dev/chainguard/static` or `glibc-dynamic` with only the runtime
//!   packages: no shell, no package manager, nonroot.
//! - [`lint`]: a built-in Dockerfile linter (hard-coded rules, hadolint-lite)
//!   over the [`dockerfile`] parser. Every template passes it once pinned.
//! - [`pin`]: resolve base images to digests (`tag@sha256:…`) when the user
//!   asks. Nothing here ever pins or re-pins on its own.
//! - [`detect`]: which stack a project is, from its files.
//! - [`sandbox`]: run a command against a copy of the project in a locked-down
//!   container (no network by default, read-only root, nonroot, no
//!   capabilities, pids/memory/CPU limits, a timeout) and report what it
//!   changed in the copy for review. The real project is never written.
//! - [`runtime`]: find docker or podman and explain when neither works.
//! - [`uibuilder`]: container files for projects the UI builder generates.
//!
//! Everything shells out to the `docker`/`podman` CLI with a fixed argv; no
//! shell is involved on the host.

pub mod detect;
pub mod dockerfile;
pub mod lint;
pub mod pin;
mod render;
pub mod runtime;
pub mod sandbox;
pub mod templates;
pub mod uibuilder;
mod util;

pub use detect::{detect, DetectedStack, Detection, StackKind};
pub use lint::{lint, lint_project, Finding, LintReport, Severity};
pub use runtime::{detect_runtime, Runtime, RuntimeKind, RuntimeStatus};
pub use sandbox::{run, run_with, SandboxProfile, SandboxRequest, SandboxResult, SandboxStack};
pub use templates::{catalog, render, TemplateId, TemplateParams};
