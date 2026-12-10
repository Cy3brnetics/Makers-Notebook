# ADR 0013: Phase 7 completed: rendering measurements, offline libraries, Box studio handles and outlines

- **Status:** Accepted (2026-11-13). Extends ADR 0005 and ADR 0011.
- **Scope:** `roadmap-detailed.md` Phase 7, §2.5 R4–R5, §3.12.

## Findings that decide the rendering items

Measured in the real app (WebKitGTK 2.54.2, Linux, `tests/e2e/run.py`):

- `crossOriginIsolated` is `true`, but **`SharedArrayBuffer` is undefined**. Threaded OpenSCAD WASM needs it, so the threaded build cannot run in this webview, and the "threaded vs single-threaded" benchmark cannot be done here. The single-threaded Manifold build takes about 150 ms on the test model (ADR 0005), so nothing is waiting on threads.
- **`navigator.gpu` is undefined**: no WebGPU in this webview.
- `OffscreenCanvas` with a WebGL2 context and `transferControlToOffscreen` are available.
- Frame times: a 524,288-triangle mesh (drawn twice, front and back faces: 1,048,578 triangles) at 719×539 orbits at **p50 1.0 ms, p95 7.0 ms** (`Viewer.benchmark`, GPU-synchronised with a 1-pixel readback). The 60 fps budget is 16.7 ms.

## Decisions

1. **Threaded WASM: not built.** Revisit when the webviews expose `SharedArrayBuffer` under COOP/COEP. The e2e suite prints the capability on every run, so the change will show up.
2. **WebGPU: not built.** No target webview here exposes it, so a WebGPU path could not be tested. The self-test records `webgpu`, so a later change can turn it on where it exists.
3. **Offscreen rendering: not needed for the budget.** On-demand rendering on the main thread meets the 60 fps budget with a large margin at a million triangles. A worker renderer would also need camera controls, picking and overlays proxied across threads. The `Viewer.benchmark` check stays in the e2e suite (p95 must be under 16.7 ms), so a regression fails the build instead of going unnoticed.
4. **Offline libraries: export, import and vendoring instead of bundling.** Shipping BOSL2, NopSCADlib (GPL-3.0), MCAD (LGPL-2.1) and the others inside the app would add megabytes and mix licences into the app's distribution. Instead:
   - **Add to project** copies an installed library (without `.git`) into `.maker/libraries/`, which is searched first, so the project renders offline and on any machine and can be committed under the library's own licence.
   - **Export bundle** packs every installed catalog library into a `.tar.zst` in the project; **Import bundle** installs from such a file (or any zip/tar) into the app's library dir, refusing paths that escape the archive and keeping existing libraries.
5. **On-mesh handles in Box studio files.** The 3D column of a Box studio file shows four draggable badges: Width (right face), Depth (back face), Height (front top edge) and Wall (left wall top). They follow the camera (re-projected after every frame), stay inside the viewport and are nudged apart if they would overlap. Dragging converts screen movement to millimetres along the handle's axis (using the viewer's projection), snaps to 0.5 mm (wall: 0.1 mm), and on release writes the parameter block. The model re-renders and Box studio updates. The geometry is not re-rendered during the drag; the badge shows the value.
6. **Custom outlines from SVG or DXF.** Each closed shape or path subpath of an SVG (`path`, `polygon`, `rect`, `circle`, `ellipse`, `polyline`) is sampled with the browser's `getPointAtLength` (240 points, so curves and arcs come out smooth), or each closed `LWPOLYLINE`/`POLYLINE` of an ASCII DXF is read (bulges become arcs). Points are normalised to 0..1 per axis, y up in shared bounds, and written to the parameter block as `$mn_outline`. A single contour uses the original flat point list. Compound outlines store the outer contour first, followed by enclosed contours. Each nesting level alternates between material and void. Because it is an OpenSCAD special variable, files written before this change still work without editing their `mn_box(...)` call. Width and depth scale the outline; loading one sets depth to match its proportions. Dividers are now clipped to the inside of the outline, which also fixes dividers poking through round and heart-shaped walls.

## Still not built

Sliding-lid and gasket options in the studio (library modules usable from code) and removable slotted dividers.
