# ADR 0005: OpenSCAD 2025 WebAssembly with Manifold as the default CAD engine

- **Status:** Accepted (2026-11-07)
- **Scope:** Phase 7, `roadmap-detailed.md` §3.12, §2.5 R4–R5.

## Measurements (this machine, one boolean-heavy test model)

| Engine | Time | Notes |
| --- | ---: | --- |
| OpenSCAD 2025.01.19 WASM, Manifold | 150 ms | `openscad-wasm-prebuilt` 1.2.0 under Node |
| OpenSCAD 2025.01.19 WASM, CGAL | 8,333 ms | same build |
| OpenSCAD 2021.01 native, CGAL | 1,423 ms | distro package |

Model: `$fn=48; difference(){ cube(30,center=true); for(i=[0:7]) rotate([0,0,i*45]) translate([10,0,0]) cylinder(h=40,r=4,center=true); sphere(17); }`

## Decision

1. Render with the WASM build and `--backend=manifold` in a Web Worker. Each render uses a fresh module instance (Emscripten `main` runs once per instance).
2. Keep the native `openscad` CLI as an optional engine (Settings), for users with a newer native build or system-installed libraries.
3. Geometry parsing (STL/OBJ/3MF), G-code, the customizer parser and 3MF export live in `crates/mn-cad` (Rust, tested). The viewport is Three.js on WebGL2.

## Not decided / not measured

- The WASM build is single-threaded, so the roadmap's threaded-vs-single benchmark (R5) cannot be run yet.
- The 11 MB engine is loaded lazily in the worker, the first time a `.scad` file is rendered.

## Licensing

The WASM engine is OpenSCAD (GPL-2.0-or-later). Shipping it inside the app has consequences for how the app may be distributed. This joins the open licence decision in `AUDIT.md` (Open decisions #6). Until it is settled, the engine stays an npm dependency loaded at runtime, not vendored source.

## Library paths

The WASM build searches `/libraries`. The worker writes project files under `/project/…` and every library directory's files under `/libraries/…`, which matches how `include <BOSL2/std.scad>` resolves on a desktop install.
