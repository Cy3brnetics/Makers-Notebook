# CAD and PCB

![OpenSCAD with live preview](../images/cad.png)

## OpenSCAD

Open a `.scad` file and press **3D**:
- **Rendering:** the file renders in the app (OpenSCAD compiled to WebAssembly, with the Manifold backend) and re-renders as you type.
- **Customizer:** sliders and fields generated from the file's annotated parameters (`width = 90; // [60:140]`).
- **Viewing:** orbit, pan and zoom, section planes, and a **measure** tool (point-to-point distances).
- **Print bed check:** a warning when the part leaves the print bed.
- **Export** to STL and 3MF; **Diff vs…** compares two revisions of a model in 3D.
- **Libraries:** a manager installs BOSL2, NopSCADlib, MCAD and others, and can export or import them for offline machines.

## Box studio

`Ctrl+K Z` creates parametric boxes and enclosures from a bundled OpenSCAD library (`mn_box.scad`):
- hinges, snap latches, magnet pockets and Gridfinity bases;
- gaskets, inserts and standoffs, label slots;
- compartments you split and resize in a 2D floor plan, and drag handles on the 3D model;
- custom outlines from SVG or DXF.

The result is ordinary OpenSCAD code you can keep editing.

## G-code

G-code files open in a **toolpath viewer** with a layer scrubber and travel moves shown separately. Slicers (OrcaSlicer, PrusaSlicer, Bambu Studio…) can be launched with the model, and new G-code is picked up automatically.

## KiCad

`.kicad_sch` and `.kicad_pcb` files render in the app, with layer toggles on boards:
- **Cross-probing:** click a part on the schematic to highlight it on the board, and the other way round.
- **Nets:** click a net to highlight its copper.
- **BOM:** exports parts grouped by value, footprint and manufacturer part number.
- **Visual diff:** compares a schematic or board against any earlier revision.

## Datasheets

PDFs open in a datasheet column (pdf.js) with search and highlights. **Notes** are boxes on the page, stored next to the PDF as `<file>.pdf.notes.json`, so they travel with the project.
