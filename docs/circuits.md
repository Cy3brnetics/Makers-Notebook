# Circuits: breadboard, schematic, PCB

The circuit editor lets you lay a circuit out on a virtual breadboard, see it
as a schematic, turn it into a 2-layer PCB, check it and export it. You can
work by hand, or Blade can build it through typed ops. Every part, wire,
symbol, trace and via records who made it.

- Crate: `crates/mn-circuit` (library, models, router, checks, exports, ops).
- Frontend: `src/lib/circuit/` (types, helpers, command wrappers) and
  `src/lib/components/circuit/` (`CircuitColumn.svelte` and its views).
- Files: `circuits/<name>.circuit.json`.

## The file

The file is versioned (`schema_version`, currently 1) and written in a fixed
order: parts in natural reference order (R2 before R10), everything else by
id, floats rounded to 0.001, pretty-printed JSON. Two saves of the same
circuit are byte-identical, so diffs in version control stay readable. A file
from a newer app version is refused, not misread.

```json
{
  "schema_version": 1,
  "name": "blink",
  "rev": 12,
  "parts": [
    { "ref": "R1", "part": "resistor", "value": "220Ω",
      "origin": { "kind": "ai", "agent_id": "blade", "model": "qwen3.5-9b" },
      "bb": { "x": 22, "y": 6, "rot": 0, "span": 4 },
      "sch": { "x": 101.6, "y": 30.48, "rot": 0, "origin": { "kind": "tool", "name": "schematic" } },
      "pcb": { "x": 12.7, "y": 8.89, "rot": 0, "origin": { "kind": "tool", "name": "pcb-convert" } } }
  ],
  "breadboard": { "boards": [ … ], "wires": [ { "id": "w1", "a": "bb1:a15", "b": "bb1:a22", "color": "yellow", "origin": … } ] },
  "schematic": { "wires": [ … ], "labels": [ { "id": "l1", "net": "GND", "pin": "U1.14", "at": [60.96, 45.72], "power": true, "origin": … } ] },
  "pcb": { "board": { "w": 70, "h": 50, "origin": … }, "rules": { … }, "traces": [ … ], "vias": [ … ], "pours": [] },
  "links": [ { "a": "U1.34", "b": "R1.1", "origin": … } ]
}
```

Pins are written `REF.NUM` (the pin number), holes `BOARD:HOLE`.

## Who made it (origin)

```
origin: { kind: "manual", who } | { kind: "ai", agent_id, model } | { kind: "tool", name }
```

The origin is set by whoever applies the op, never by the op itself. Ops have
no origin field, and unknown fields are rejected, so a model can't claim to be
you. The UI applies ops as `manual`; AI tools apply them as `ai` with the
session's agent id and model; generated output is `tool`:

| Tool name | What it makes |
|---|---|
| `router` | PCB traces and vias from Autoroute |
| `pcb-convert` | footprint placement from Convert to PCB |
| `schematic` | symbol layout and the wires and labels that "Draw missing connections" adds |
| `auto-breadboard` | breadboard placement and jumpers |

Moving or editing something keeps its origin and records the editor in
`edited`. `origin_summary()` returns text like *"12 parts placed by you, 5 by
qwen3.5-9b; 30 traces autorouted (tool), 4 hand-routed; …"* plus counts per
element kind. Each view can show origin badges and filter (dim) by origin.

To keep origins honest, AI tools must not be able to write `*.circuit.json`
directly: deny `write_file`/`edit_file` on that pattern and route changes
through the circuit tools.

## Views and how they stay in sync

The netlist is never stored. It's derived from:

- **breadboard**: legs in holes (real tie points) and jumper wires;
- **schematic**: wires and same-name labels (power symbols are labels);
- **links**: connections made with `connect` and not drawn anywhere yet.

A connection made in any view joins the shared netlist. Each view also keeps
its own connectivity, so a connection that exists in the netlist but isn't
drawn in a view shows there as a dashed **unrouted** line until you draw it.
To remove a connection, remove it from every view (`disconnect` removes the
links and schematic wires between two pins). The PCB never adds connections;
it implements them, and its ratsnest comes from the copper.

### Breadboard

- Board sizes: full (830 tie points, 63 columns), half (400, 30 columns) and
  mini (170, 17 columns, no rails).
- Rows a–e and f–j are split by the centre channel, and each column of five
  is one node.
- Rails: `tp`/`tn` on top and `bp`/`bn` at the bottom (+ and −), with holes in
  groups of five. Rail holes are named by the column they line up with
  (`tp3`). Full boards split each rail between columns 31 and 33 unless
  bridged (`split_rails: false`).
- A part is placed by the hole its pin 1 goes in. Rotation is 0/90/180/270,
  counter-clockwise. Resistors and diodes have a lead `span`.
- Modules may be wider than the board. Pins that don't land in a hole are
  floating, and you wire to them directly (`U1.SDA` as a wire end).
- Parts that don't plug in (Uno, servo, stepper, heater, batteries) sit beside
  the board.
- **Shorts** are reported in two cases: two pins of one part in the same strip
  (for example a DIP that doesn't straddle the channel), and two different
  supplies joined, such as 3V3 and GND in one column.
- UI:
  - Drag parts; they snap to holes.
  - Drag from one hole to another to add a jumper in the chosen colour (hold
    Alt to start a jumper over a part).
  - Hover a hole to light up everything on its net.
  - With a part selected, R rotates and Delete removes it.
  - From the palette, pick a part, then click a hole (R rotates while placing).
- **Auto breadboard** places unplaced parts and wires every connection,
  deterministically:
  - Placement order: modules straddling the channel on the left, then ICs,
    then three-lead parts, then two-lead parts bridging the channel.
  - Ground goes to the − rails in black and the main supply to the + rails in
    red (a second supply in orange). Rails are bridged where needed.
  - Signals get one colour per net.

### Schematic

- **Tidy layout** is deterministic and groups parts by function: power on the
  left, microcontrollers, passives next to the part they serve, peripherals on
  the right. Everything snaps to the KiCad grid.
- **Draw missing connections** handles only the connections the schematic
  lacks:
  - short two-pin nets become a wire;
  - power nets get power symbols;
  - everything else gets net labels.
- UI:
  - Drag symbols.
  - Click a pin, then another pin, to draw a wire.
  - Click a pin and type a name to add a net label.
  - R rotates the selected symbol.

### PCB

- **Convert to PCB** (or "Re-place from breadboard") places footprints from
  their breadboard positions. It keeps the relative arrangement, compacts it
  onto the board, pushes connectors to the nearest edge and removes overlaps.
  If that strands a part, it packs again from the top-left corner.
- The board outline is fitted, or the size you give. Module bodies may reach
  the edge; copper keeps the edge clearance.
- Layer toggles: top and bottom copper, silk, pads and mask, ratsnest, DRC
  markers. Drag footprints (0.635 mm snap); R rotates.
- **Design rules** (JLCPCB 2-layer friendly defaults, all editable with
  `set_rule`):

  | Rule | Default |
  |---|---|
  | clearance | 0.2 mm |
  | signal trace | 0.25 mm |
  | power trace (GND, 3V3, 5V, VBAT… and supply-pin nets) | 0.5 mm |
  | via | 0.6 / 0.3 mm |
  | minimum width | 0.15 mm |
  | minimum drill | 0.3 mm |
  | annular ring | 0.13 mm |
  | edge clearance | 0.5 mm |
  | mask expansion | 0.05 mm |

### Built-in router

- **Grid and search**: an A* maze router on a 0.254 mm grid, 8 directions, two
  layers with vias. Top prefers horizontal and bottom vertical (swapped on
  alternate passes), with costs for turns and vias.
- **Clearance**: enforced with claim maps per trace-width class, so a trace
  centre only crosses cells within `half width + clearance` of its own net's
  copper.
- **Net order and growth**: shortest nets first. Each net grows as a tree, so
  pads can join existing copper with T junctions.
- **Rip-up and retry**: nets that fail go first on the next pass, for up to 6
  passes or 60 s. The best pass is kept.
- **Honest failure reporting**: nets that can't be routed are listed by name
  and stay as ratsnest. DRC's `unrouted` list matches the router's `failed`
  list exactly (an acceptance test checks this).
- Your own traces and vias are kept as obstacles; earlier router output is
  replaced.
- **Measured**: the ESP32 MP3 player (Feather ESP32-S3 Reverse TFT, UDA1334A,
  microSD breakout, JST battery) on 70×50 mm routes completely (17 traces,
  3 vias) in about 125 ms in a release build, and DRC is clean.
- **Limits**:
  - Grid router only: no push-and-shove, length matching or differential
    pairs.
  - Copper pours are filled for Gerbers but don't count as connections in DRC
    yet.
  - For dense boards, export Specctra and use Freerouting (below).

### Checks

**ERC:**

- shorts;
- unconnected required pins (on parts that are wired at all);
- power inputs with no supply (a power connector counts as a supply);
- two outputs tied together, and two supplies on one net;
- voltage domains (a 5 V output into a 3.3 V-only pin is an error);
- pull-ups to a higher rail than a pin tolerates;
- I2C without pull-ups (on-board pull-ups count);
- LED without a series resistor, and LED current above 25 mA;
- missing decoupling capacitor on IC and regulator supply pins (AMS1117:
  ≥10 µF on the output);
- supply current budget against an estimate of the load;
- ESP32 flash pins in use.

**DRC:**

- copper clearance and shorts, with exact geometry;
- unrouted connections;
- overlapping courtyards;
- parts off the board;
- board edge clearance;
- minimum track width, drill and annular ring;
- acute angles (acid traps; warning only).

Click a finding to highlight its parts in the right view.

## Part library

The library is typed and hard-coded in `crates/mn-circuit/src/parts/`. Each
part has a breadboard graphic, a schematic symbol, a footprint (with its
KiCad name), electrical data (pin types, voltage limits, supply budgets, load
estimates) and inventory SKU hints. Footprint geometry follows the KiCad 8
standard libraries; module pin maps come from the vendors.

| Part | Pin map source |
|---|---|
| Resistor, ceramic and electrolytic caps, 3 mm/5 mm LED, 1N4148 diode, 2N3904/2N3906 (TO-92), IRLZ44N (TO-220), 6 mm button, SPDT slide switch, 3386P trimmer, 12 mm buzzer | KiCad standard symbols and footprints |
| Pin headers 1×N and 2×N (1–40), JST-PH 2-pin | KiCad Connector libraries; Adafruit polarity (1 −, 2 +) |
| DIP-8/14/16, NE555 | KiCad Package_DIP; TI NE555 datasheet |
| LM7805, AMS1117-3.3 (SOT-223) | ST L78 and AMS1117 datasheets |
| ESP32-DevKitC V4 (38-pin) | Espressif user guide J2/J3 tables; rows 25.40 mm apart from Espressif's dimension DXF |
| Feather ESP32-S3 Reverse TFT (5691), Feather ESP32-S3 (5477) | Adafruit Eagle schematics and boards (header → net), arduino-esp32 `pins_arduino.h` for GPIOs, KiCad `Module:Adafruit_Feather` numbering. The Reverse TFT is mirrored (display side up, long header on the right) |
| Arduino Nano, Arduino Uno R3 (as a shield) | KiCad `Module:Arduino_Nano` / `Module:Arduino_UNO_R3` |
| Raspberry Pi Pico | Pico datasheet, KiCad `Module:RaspberryPi_Pico_Common_THT` |
| UDA1334A I2S DAC (3678), microSD breakout (4682, 3 V only), 1.14" ST7789 TFT (4383) | Adafruit Eagle schematics and boards |
| 0.96" SSD1306 OLED (GND VCC SCL SDA), generic 1.3" ST7789 (7-pin) | common module silkscreens (some OLEDs swap GND and VCC: check yours) |
| SG90 servo, A4988, TMC2209 (BTT layout), NEMA17 4-wire | TowerPro datasheet, Pololu 1182, BTT wiki |
| 18650 holder, LiPo on JST-PH, MP1584-style buck module, 100k NTC thermistor, heater cartridge, D4184 MOSFET heater board | datasheets and common module layouts (cited per part) |

The Arduino Nano and Pi Pico appear in both this library and the pinout
explorer (`src/lib/pinouts.ts`). Their header order is cross-checked through
`src/lib/circuit/pinouts.fixture.json`: the Rust test writes the fixture, and
a vitest test compares it with `BOARDS`.

## Ops (for people and models)

`ops_schema()` returns a compact description of the ops for model prompts,
under 6 kB.

| Op | Fields |
|---|---|
| `add_breadboard` | `kind` (full, half, mini), `id`?, `at`? |
| `place_part` | `part`, `ref`?, `value`?, `at`? (hole or `[x, y]`), `rot`?, `span`? |
| `move` | `ref`, `view`?, `to`, `rot`?, `span`? |
| `rotate` | `ref`, `view`?, `deg`? |
| `delete` | `id` |
| `connect` | `a`, `b` |
| `disconnect` | `a`, `b` |
| `add_wire` | `view` (breadboard or schematic), `from`, `to`, `color`? |
| `set_wire_color` | `id`, `color` |
| `set_value` | `ref`, `value` |
| `set_label` | `pin`, `name` |
| `set_board_size` | `w`, `h`, or `auto` |
| `set_rule` | `name`, `value` |
| `autoplace` | `view` |
| `autoroute` | `view` (breadboard = jumpers, schematic = wires and labels, pcb = traces), `passes`? |
| `auto_breadboard` | `board`? |
| `convert_to_pcb` | `w`?, `h`? |
| `add_trace` | `layer`, `points`, `net`?, `width`? |
| `add_via` | `at`, `net`? |
| `add_pour` | `net`, `layer`? |
| `run_erc`, `run_drc` | none |

How ops behave:

- **Names**: pins accept a number, a name or a silk label (`U1.GPIO2`,
  `U1.IO2`, `R1.1`). Values are parsed: `4k7` becomes `4.7kΩ`, `100n` becomes
  `100nF`.
- **Mistakes** come back with the nearest valid names, for example `"U1.GPIO
  2"` → *did you mean U1.GPIO2?*
- **Atomic ops, partial batches**: each op is all or nothing. In a batch,
  failed ops are reported and skipped.
- **Model context**: `circuit_summary()` gives a compact text with parts, nets,
  unrouted counts, checks and origins.

## Exports

| Export | Notes |
|---|---|
| `.kicad_sch` | KiCad 7 format (opens in 7, 8, 9). Embedded symbol definitions, power symbols, labels, wires on pin ends |
| `.kicad_pcb` | KiCad 7 format. Embedded footprints with pad nets, outline, tracks, vias, zones. Footprints link to their symbols through shared, deterministic UUIDs |
| `.net` | KiCad "E" netlist. The importer reads it back, and imported netlists can go straight onto a breadboard |
| Gerber RS-274X (X2) | `-F_Cu.gtl`, `-B_Cu.gbl`, `-F_Mask.gts`, `-B_Mask.gbs`, `-F_Silkscreen.gto` (outlines and stroke-font references), `-F_Paste.gtp`, `-Edge_Cuts.gm1` |
| Excellon drill | `.drl`, plated holes, metric |
| Pick and place CSV | JLCPCB columns |
| BOM | CSV (`sku,qty,ref,…`, readable by the inventory's BOM import) and a Markdown note with `- @part-sku(SKU) xN REFS` lines |
| Specctra `.dsn` | For Freerouting (not bundled; nothing is downloaded): route it there, then import the session into KiCad |
| SVG and PNG | Snapshots of each view. The PNG comes from the crate's own rasteriser, no dependencies |
| ```wiring block | Markdown for notes: `D1 K (a27) -> U1 GND (b7) : black  # GND` |

KiCad round trips are tested by re-reading the exports with `mn-kicad`.

## Registration (for the app shell)

### Column

```ts
// src/lib/state.svelte.ts: Column union
| { id: number; kind: "circuit"; path: string; tab?: "breadboard" | "schematic" | "pcb" | "bom" | "checks" }
// openPathColumn kinds += "circuit"
export const isCircuit = (p: string) => /\.circuit\.json$/i.test(p);
export const openCircuit = (path = "circuits/main.circuit.json") => openPathColumn("circuit", path);
// openFile: isCircuit(path) → openCircuit(path); filemenu: "Circuit editor" for .circuit.json,
// "Import as circuit" for .net (circuitApi.importNetlist(path, "circuits/<stem>.circuit.json"))
```

```svelte
<!-- ColumnView.svelte -->
import CircuitColumn from "./circuit/CircuitColumn.svelte";
{:else if col.kind === "circuit"}
  <CircuitColumn column={col} index={i} />
```

The column listens for `mn:file-changed` with `{ path }` and reloads when an
AI tool changes the file.

### Tauri commands

All of these are thin wrappers over `mn_circuit::api` and `mn_circuit::ops`.
`root` is the open project.

| Command | Args | Returns | Calls |
|---|---|---|---|
| `circuit_catalog` | none | `Vec<CatalogEntry>` | `api::catalog()` |
| `circuit_create` | `path, name` | `Bundle` | `api::create(root, path, name)` |
| `circuit_load` | `path` | `Bundle` | `api::load(root, path)` |
| `circuit_apply` | `path, ops: Vec<Value>, actor: Origin` | `{ bundle, report: ApplyReport }` | `api::apply_file(root, path, ops, &actor)`. Only the UI calls this; reject `actor.kind != "manual"` |
| `circuit_restore` | `path, json` | `Bundle` | `api::restore(root, path, json)`. UI undo only, never an AI tool |
| `circuit_autoroute` | `path, passes: Option<u32>, on_progress: Channel<Progress>` | `{ bundle, report: RouteReport }` | `api::autoroute_file(root, path, passes, &mut \|p\| { ch.send(p); !cancel_flag(path) })`; run in `spawn_blocking` |
| `circuit_cancel_route` | `path` | `()` | set an `AtomicBool` per path that the progress closure reads |
| `circuit_export` | `path, kind, out_dir: Option<String>` | `Vec<String>` (written paths) | `api::export_file(root, path, kind, out_dir)`. Kinds: `kicad gerbers pnp bom dsn svg png wiring netlist all` |
| `circuit_import_netlist` | `net_path, out` | `Bundle` | `api::import_netlist(root, net_path, out, &manual)` |
| `circuit_ops_schema` | none | `Value` | `mn_circuit::ops_schema()` |
| `circuit_summary` | `path` | `String` | `store::load(root, path)?.summary()` |

### AI tools

All AI tools are in the `cad` group. Add `agent: Option<(agent_id, model)>` to
`aitools::Ctx`, and build `Origin::ai(agent_id, model)` from it, never from
tool arguments.

| Tool | Run | Schema | Description |
|---|---|---|---|
| `circuit_summary` | `Read` | `{path}` | Parts, nets, unrouted connections, ERC findings and who made what in a circuits/*.circuit.json file. Read before changing a circuit. |
| `circuit_ops_schema` | `Read` | `{}` | The circuit ops and their fields. |
| `circuit_find_part` | `Read` | `{query, max_results?}` | Search the part library (`library().search`): id, name, pins with names. |
| `circuit_apply_ops` | `Edit` | `{path, ops: array (max 100)}` | Apply ops to a circuit file as you (the AI). Build: `store::load` → `apply_all(&mut c, ops, &Origin::ai(..))` → `Plan { new: c.to_json(), extra: report }`. The diff shows the JSON change; failed ops come back with suggestions. |
| `circuit_check` | `Read` | `{path}` | ERC plus DRC findings (`c.erc()`, `c.drc()`). |
| `circuit_autoroute` | `Edit` | `{path, passes?}` | Route the PCB (needs `convert_to_pcb` first). Traces are tagged `tool: router`. Reports the nets that failed. |
| `circuit_export` | `Act` | `{path, kind}` | Write fabrication files (`api::export_file`). |

Deny `write_file`, `edit_file` and `append_to_file` on `**/*.circuit.json`, so
origins can't be forged by editing the file directly.
