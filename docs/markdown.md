# Markdown in notes

Notes are plain Markdown files, written the way Obsidian writes them. Everything on this page is stored as text in the note, so it still reads well in Obsidian, on GitHub and in any text editor. Maker's Notebook draws it in colour and makes some of it clickable.

The vocabulary is fixed on purpose: you (or an AI model) pick from the names below and don't write HTML. Raw HTML in a note is shown as text, never run.

Type `/` at the start of a line to insert any block from the [block library](#block-library). `Ctrl+Alt+D` inserts a sketch.

## Colour

**Palette.** Hues: `red orange yellow green teal blue purple pink gray`. Meanings: `ok warn error info muted`. A few aliases also work (`grey`, `cyan`, `success`, `warning`, `danger`, `fail`). Each name takes its colour from the current design, in light and dark schemes.

| Write | You get | Plain Obsidian / GitHub |
|---|---|---|
| `{red}(hot wire)` | red text; Markdown works inside: `{ok}(**passed**)` | `{red}(hot wire)` as written |
| `==text==` | yellow highlight (unchanged) | highlight (Obsidian), `==text==` (GitHub) |
| `==green:all good==` | green highlight | highlight showing `green:all good` |
| `{{badge:ok\|Passed}}`, `{{badge:wip}}` | a coloured pill; with no palette name it's grey | as written |
| `#ff8800`, `rgb(0 128 255)`, `` `hsl(200 50% 40%)` `` | a small colour chip before the value | the value |
| `\| 3.28 V {.ok} \|` (at the end of a table cell) | a tinted cell | `{.ok}` stays in the cell |
| `> [!note\|purple] Title` or `> [!teal] Title` | a callout in that colour | Obsidian ignores the colour and keeps the callout |

**Why `{colour}(text)`.** It's short, no other Markdown uses it, and Markdown inside it still works (links, bold, code). `==colour:text==` is kept for highlights because `==` already means highlight. A `#hex` with no digits and fewer than 6 characters stays a tag, so `#bad` is still a tag.

In a table cell, write a badge as `{{badge:ok\|Passed}}`; the `\|` stops the pipe splitting the cell.

## Tasks and progress

- `- [ ] task` / `- [x] task`: click the box in the rendered view to tick it (the source line changes).
- Every heading whose section has tasks shows a small `done/total` bar. Tasks in subsections count towards the headings above them too.
- `[progress:: 40/100]` or `[progress:: 40%]` shows a bar. Click the bar to set it (5 % steps). The note keeps the form you wrote.

## Controls and calculations

Inline fields (Dataview style, `[key:: value]`) become controls. Changing one writes the new value back into its own `= value` on that line, so the note always holds the current value.

| Write | Control |
|---|---|
| `[slider:: servo_angle 0..180 = 90]` (optional `step 5` before `=`) | slider |
| `[toggle:: led = on]` | switch (`on` / `off`) |
| `[select:: mode idle\|run\|sleep = idle]` | drop-down |
| `[number:: r1 = 4k7]` | text box that takes engineering values |
| `[vin:: 5]` | a plain variable (any field with a numeric value) |

A field that doesn't fit these forms (for example `[author:: Ada]`) is left as written, for Dataview.

`{{= expr}}` shows a computed value, and the result updates when a control changes. Add `| unit` to format with an engineering prefix, or `| 2` for two decimal places:

```markdown
[number:: vs = 5] V, [number:: vf = 2] V, [slider:: i_ma 1..30 = 10] mA
LED resistor: {{= led_r(vs, vf, i_ma / 1000) | Ω}}     → 300 Ω
Divider: {{= divider(vs, 10k, 4k7) | V}}               → 1.598 V
```

Expressions understand numbers, `+ - * / % ^ ( )`, the suffixes `p n u µ m k M G` (`4.7k`, `4k7`, `100n`), `pi` and `e`, plus these functions:

- general: `min max round(x, digits) floor ceil sqrt abs log10 ln sin cos deg rad map(x, a, b, c, d)`
- maker helpers: `divider(vin, r1, r2)`, `led_r(vs, vf, i)`, `ohm(v, i)`, `watts(v, i)`, `par(r1, r2, …)`, `rc_fc(r, c)`

That's the whole language. Expressions can't reach anything outside the note's own variables (no `eval`). An error shows as a ⚠ with the reason on hover. In other editors the field and the `{{= …}}` text stay as written.

## Sections

- **Tabs**: a ` ```tabs ` fence. Each `--- Name` line starts a tab, and the content of each tab is normal Markdown. Elsewhere it shows as a code block.

  ````markdown
  ```tabs
  --- Arduino
  `digitalWrite(2, HIGH);`
  --- MicroPython
  `Pin(2, Pin.OUT).on()`
  ```
  ````
- **Folding**: callouts fold as in Obsidian (`> [!note]-` starts folded, `+` starts open). Headings that have content get a ▾ caret in the rendered view. Clicking it folds the section in the view only; the note doesn't change. A note that must open folded should use a folded callout.

## Code and links

- Code blocks get a **Copy** button (shown on hover).
- `src/main.cpp:42`, `lib/a.py:7:3` or `` `main.py:12` `` become links that open the file at that line. Paths are relative to the project; `./` or `../` paths are relative to the note.
- ` ```lang {run} ` cells run in place (see [ADR 0023](adr/0023-executable-notebook-cells.md)).

## Code colours and structure

**Code blocks are coloured block by block**, in the editor and in the rendered view, with the editor's colours (so they follow the design, light or dark):

- The info string picks the grammar. Common aliases work: `js`, `ts`, `py`, `c`/`cpp`/`c++`/`ino`/`arduino`, `rs`, `sh`/`bash`/`zsh`/`console`, `yml`, `kt`, `scad`/`openscad`, `patch` and so on, plus any file extension the editor knows (` ```toml `, ` ```rb `). Grammars load the first time they're needed.
- An unknown info string (` ```nim `, ` ```gcode `, ` ```mermaid `) gets **standard syntax** (below). The info string still helps: ` ```gcode ` knows `;` and `( )` comments.
- A fence with no info string is identified from its content (`#include`, `<?php`, a JSON value …), and gets standard syntax otherwise.
- ` ```text `, ` ```txt `, ` ```plain ` and ` ```output ` stay uncoloured.
- In the editor, YAML front matter (`---` … `---` at the top) and `$$ … $$` math blocks are styled too.

The rendered view only ever emits escaped text inside `<span class="hl-…">`, so code can't inject markup. **Copy** copies the plain text.

**Standard syntax** is what any file gets when no grammar knows it (an unknown extension, or none). It colours strings, numbers (including `4k7`, `100n`, `3.3V`, `0x1F`), comments, common keywords from many languages, function calls, `CONSTANTS`, types, `@decorators`, `#directives`, `key: value` / `key = value` lines, `[sections]`, URLs, paths and `$VARS`. Comment styles (`//`, `/* */`, `#`, `--`, `;`, `%`, `<!-- -->`, `(* *)`, `REM` …) are guessed from the file's extension and its text. Text that reads like prose gets only numbers, links and quotes. The language chip offers **Standard syntax** and **Plain text** (no colours at all) as choices.

**Structure tints** are faint bands that show where things begin and end:

- Code: functions, methods, classes and modules get a light band, a little deeper when nested (up to three levels). The block holding the cursor is a touch stronger and has a thin accent line on its left. Known languages use their syntax tree; others use braces, `begin … end` words, indentation and `[sections]`.
- Markdown source: each section (a heading up to the next heading of the same or higher level) is tinted by its heading level. Paragraphs, lists, quotes, tables, front matter, code and math each get their own faint rule or tint. The section and block under the cursor are slightly emphasised.
- Rendered view: lighter still. Headings get a band in their level's colour, and paragraphs and lists a short rule in the margin.

Right-click in the editor → **Structure tints** → Off / Subtle (default) / Medium. The choice applies to every open editor at once and is kept on this device (`mn.editor.structureTints`). Tints are translucent, so the selection, the current line, search matches and diagnostics stay visible. With high contrast (the TTY design, or the system's "more contrast" setting) they become left rules only.

## Diagrams

**Flowcharts** use Mermaid syntax in a ` ```mermaid ` fence. GitHub and Obsidian render the same fence with Mermaid. Maker's Notebook draws simple `flowchart`/`graph` diagrams itself, without the 2 MB Mermaid library: nodes `A[box]`, `B(round)`, `C{decision}`, `D((circle))`; edges `-->`, `---`, `-.->`, `-- label -->` and `-->|label|`; directions `TD`, `LR`, `BT` and `RL`; and chains like `A --> B --> C`. Other Mermaid diagram types (sequence, gantt and so on) show as code. ` ```flow ` is the same without the header line.

````markdown
```mermaid
flowchart TD
A[Power on] --> B{Battery ok?}
B -- yes --> C(Run)
B -->|no| D((Sleep))
```
````

**Pinout**: a ` ```pinout ` fence gives a header diagram with your signals highlighted. Pins can be written as printed (`D9`, `GP4`), as a number, or as `GPIO9`. Add a palette colour after the pin if you want one. Close board names fall back to the nearest built-in board (ESP32-S3-DevKitC-1, Arduino Nano, Raspberry Pi Pico, STM32 Black Pill, Teensy 4.1). Pins the board doesn't have are listed underneath.

````markdown
```pinout
board: esp32-s3
LED: 2, SERVO: 9 blue
BUTTON: 0 green
```
````

**Wiring**: a ` ```wiring ` fence gives a table with coloured wire chips. Write one wire per line (`from -> to : colour  # note`) or a table with From / To / Colour / Note columns. Wire colours are the palette hues plus `black white brown`, and `red/white` draws a striped wire.

````markdown
```wiring
ESP32 GPIO2 -> LED + : red  # through 220 Ω
ESP32 GND -> LED − : black
```
````

**BOM**: a ` ```bom ` fence holds a Markdown table with `Qty` and `Price` (or `Cost` / `Each`) columns. Maker's Notebook adds line totals, a part count and a grand total. A `$ € £ ¥` symbol on any price sets the currency.

## Sketches

A sketch is an SVG file next to the note, embedded with an ordinary image link:

```markdown
![sketch](attachments/sketch-lq3k9x2a.svg)
```

**Why a file.** An SVG file linked as an image shows in GitHub, Obsidian and every Markdown viewer, and it diffs as text. SVG pasted inside a fence would only show as code. The SVG is also the editable drawing: it contains only `path`, `line`, `rect`, `ellipse` and `text` elements, which the sketch pad reads back. Anything else in the file, such as scripts or links, is ignored. Strokes are simplified (Ramer–Douglas–Peucker) and coordinates rounded to one decimal, so files stay small. The background is white so the ink reads on dark pages too.

- `{{draw}}` (or `/draw`, or `Ctrl+Alt+D` in the editor) puts a **Draw** placeholder in the note. Saving the sketch writes `attachments/sketch-<id>.svg` and replaces the placeholder with the image link.
- Hover any `sketch-*.svg` image in the rendered view and click **✎ Edit** to change it.
- Tools: select/move, pen, marker, eraser (removes whole strokes it touches), line, arrow, rectangle, ellipse and text. Also: palette inks, four widths, undo/redo, snap to grid, and **Export SVG**. Pen pressure sets the stroke width. Shift keeps lines at 45° steps and makes squares and circles. Keys are listed in [keymap.md](keymap.md).

## Block library

The `/` menu and AI models both insert blocks from the same catalog (`src/lib/md/blocks.ts`). Each block has an id, a title, a description and typed params, and it renders to the Markdown described above:

| id | What it inserts |
|---|---|
| `status-table` | items with a status badge (pass, fail, wip, blocked, todo, done) and a note |
| `test-log` | dated test runs, result badges, and a pass-rate progress bar |
| `pinout` | a ` ```pinout ` block |
| `wiring` | a ` ```wiring ` table |
| `bom` | a ` ```bom ` table with totals |
| `decision` | a decision record: status badge, context, options, decision, consequences |
| `experiment` | hypothesis callout, steps as tasks, results, conclusion |
| `measurement-log` | expected vs measured, each cell marked `{.ok}` or `{.error}` against a tolerance |
| `checklist` | a heading plus tasks (the heading shows progress) |
| `color-legend` | what each colour means, as badges |
| `sketch` | a `{{draw}}` placeholder with a caption |
| `tabs` | a ` ```tabs ` block |
| `controls` | inputs plus a computed result (an LED resistor example) |
| `flowchart` | a Mermaid flowchart from a list of edges |

For AI tools, `blocksCatalog()` returns the catalog as JSON (`{ version, palette, blocks: [{ id, title, description, params: [{ name, type, description, default, options?, columns? }] }] }`). `blocksToolSchema()` returns an `insert_block` tool definition, and `renderBlock(id, params)` checks the params, fills in defaults and returns the Markdown. Param types are `string`, `number`, `boolean`, `enum`, `list` (an array of strings) and `rows` (an array of rows, each an array of cells or an object keyed by `columns`).
