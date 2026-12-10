# ADR 0035: Imaging tools

- **Status:** Accepted (2026-12-09). Records decisions already made in `crates/mn-imaging` and `src-tauri/src/imgtools.rs`.
- **Goal:** let models (and people) work with images and SVGs in a project, including small local models that cannot see images well.
- **Details:** [docs/integration.md](../integration.md) §5.

## Decisions

### 1. The code sees, the model picks
- Every tool (measure, describe, tile, compare, edit, sanitize) is a deterministic function with a JSON schema and a safety class. A model only picks an operation and its numbers; the results are measurements, not a model's guess.

### 2. Gateway tools in their own group
- `mn_imaging::tools()` is registered as gateway tools in group `image`, so policy, approvals and flows' `tools.image` grant apply like any other group. The crate does not depend on `mn-mcp`.

### 3. Paths and inputs are distrusted
- Paths are project-relative, pass the privacy policy (symlink-aware), may not start a component with `-`, and never touch `.git`, `.maker/ai`, `.maker/keys` or `.env*`.
- File size and decoded pixels are capped; the format is sniffed from magic bytes, never taken from the extension.

### 4. SVG is sanitized on the way in and out
- Every SVG is sanitized before any parse, render or edit, and again before it is written.

### 5. External programs are optional and sandboxed
- ImageMagick and similar tools are found on `PATH` at run time, started without a shell from a fixed argv in a private job folder, with a minimal environment and a kill-on-expiry timeout. ImageMagick runs under a strict private `policy.xml`. Without them the pure-Rust paths still work.

### 6. Writes are recoverable
- Writes never overwrite without `overwrite: true`, and report the previous bytes so the app can save a local-history version (text such as SVG) or a one-time `<file>.orig` copy.
- Text found in images is treated as untrusted and goes through the guard.

## Consequences

- Image work behaves the same on every model tier and can be tested without a vision model.
