# ADR 0011: Box studio: form and floorplan editor over a bundled OpenSCAD library

- **Status:** Accepted (2026-11-12).
- **Scope:** `roadmap-detailed.md` Phase 7, §3.12.5–§3.12.6.

## Decisions

1. **`mn_box.scad` is bundled and installed** into the app's OpenSCAD library dir at startup (`use <mn_box/mn_box.scad>`), refreshed when the app's copy changes. It targets OpenSCAD 2021.01 and later, so the native engine and the built-in 2025 WASM engine both render it. Every module renders as a valid 2-manifold in a native-OpenSCAD test.
2. **Compartments are a split tree** (`[]` or `["x"|"y", fraction, A, B]`), a plain OpenSCAD vector that the library walks recursively. The studio edits the tree; the same literal is readable in the code.
3. **Round trip through a marked parameter block.** The studio writes customizer-annotated assignments between two marker comments and replaces only that block on later saves; code outside it is kept. When the file changes on disk (hand edit), the studio re-reads the block.
4. **2D floorplan plus a form, not on-mesh handles.** Compartments are split, removed and resized by dragging dividers in a 2D plan; dimensions are numeric fields; the 3D column shows the result and re-renders on every save. Draggable arrow handles and dimension badges on the 3D model are not built: they need picking and handle overlays in the Three.js viewer, and the form already gives exact millimetres.

## Not built

(On-mesh handles and SVG/DXF outlines were added later: ADR 0013.) the sliding-lid and gasket options in the studio (both are library modules usable from code), removable slotted dividers.
