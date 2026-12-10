# ADR 0029: Library column: CAD parts, code and notes

- **Status:** Accepted (2026-11-18).
- **Goal:** pull ready-made pieces into a project quickly from one place:
  - parts from OpenSCAD libraries;
  - code snippets, packages and project starters;
  - note templates and note systems in the style of Obsidian.

## Decisions

### 1. One Library column with three tabs
- **Where:** `Ctrl+K =`, "Library" in the tool rail.
- **Tabs:** CAD parts, Code and Notes. Each tab searches as you type.
- **Inserting:** an "Insert" puts the piece into the most recently used editor of the right kind, through an `mn:insert` event.
  - It goes at the cursor, and any `include`/`use` lines it needs are added at the top unless already there.
  - The edit is one undoable step.
  - When no such editor is open, "New file" creates one instead.

### 2. CAD parts
- **Index:**
  - It covers every public `module` and `function` (names not starting with `_`) in the installed libraries.
  - It is built with the existing OpenSCAD lexer (`mn-cad::symbols`) and cached per library until a file in it changes.
  - Doc comments come from the line above or a trailing `//!` (NopSCADlib's style).
  - Test, example and documentation folders are skipped.
- **How each library is pulled in:**
  - NopSCADlib and BOSL2 need `include` and a prelude (`NopSCADlib/core.scad`, `BOSL2/std.scad`), because their parts are defined in global variables.
  - The others use `use <lib/file.scad>`.
- **Featured parts:** about 25 hand-picked parts, such as screws, nuts, bearings, PCBs, displays, steppers, gears, threads, rounded boxes and laser-cut boxes.
  - Each comes with working code and the includes it needs.
  - Each is rendered with the native OpenSCAD in a test, so a broken snippet fails the suite.
- **Previews:** rendered with the native `openscad` CLI to a PNG, using `OPENSCADPATH` set to the library folders, and cached by content hash. Without native OpenSCAD there is no preview, and inserting still works.
- **Catalog additions:** threads-scad (CC0), smooth-prim (CC0) and lasercut (BSD-2-Clause). Libraries without a declared licence are left out.

### 3. Code
- **Snippets:** a curated, offline set of common maker tasks for:
  - Arduino and ESP32 C++;
  - MicroPython;
  - Python on the PC;
  - OpenSCAD idioms.

  Each says which library it needs.
- **Packages:**
  - the PlatformIO registry (`api.registry.platformio.org/v3/search`, sorted by popularity), and "Add to platformio.ini", which edits `lib_deps` for a chosen environment without disturbing the rest of the file;
  - Arduino libraries stay in the Boards column's Library Manager (arduino-cli), linked from here.
- **New-project starters:** PlatformIO ESP32 (Arduino framework), ESP-IDF, MicroPython and Raspberry Pi Pico SDK (CMake), next to the existing four.

### 4. Notes in the style of Obsidian
- **Templates:**
  - **Placeholders** use Obsidian's core-template syntax: `{{title}}`, `{{date}}`, `{{time}}`, `{{date:YYYY-MM-DD}}` (a moment.js subset), plus `{{project}}`, `{{yesterday}}` and `{{tomorrow}}`.
  - **Built-in set:** daily note, meeting, build log, experiment, part, decision record, troubleshooting, idea, project hub, weekly review, test plan, 3D print log and order.
  - **Project templates** in `.maker/note-templates/` and `templates/` (Obsidian's usual folder) are listed too.
- **Daily note:** `Ctrl+K -` opens today's note in `notes/daily/`, creating it from the daily template the first time.
- **Note systems:**
  - **Lab notebook:** daily, experiments, parts and decisions folders with a hub note.
  - **PARA.**
  - **Zettelkasten.**

  Each creates folders, index notes and editable copies of its templates. It never overwrites anything.
- **Rendering:**
  - callouts (`> [!note] Title`, with the usual types and `-`/`+` folding);
  - `#tags` as chips;
  - `==highlights==`;
  - `![[image.png]]` image embeds and `![[note]]` embed links.
- **Tags:** a tag index lists every `#tag` and frontmatter tag in the project's notes, with the notes that use it.

## Not done
- Fetching parts from online catalogs (Thingiverse, Printables, KiCad libraries that need accounts).
- Full transclusion of embedded notes; `![[note]]` links to the note instead.
- A graph view.
