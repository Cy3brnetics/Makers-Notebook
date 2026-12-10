// Types mirroring crates/mn-circuit (serde JSON). Coordinates: breadboard in
// 0.1 in pitches, schematic and PCB in mm (y down).

export type P = [number, number];
export type View = "breadboard" | "schematic" | "pcb";
export type Tab = View | "bom" | "checks";

export type Origin =
  | { kind: "manual"; who: string }
  | { kind: "ai"; agent_id: string; model: string }
  | { kind: "tool"; name: string };

export type OriginFilter = "all" | "manual" | "ai" | "tool";

export type Prim =
  | { t: "line"; a: P; b: P; w: number }
  | { t: "rect"; a: P; b: P; w: number; fill: boolean }
  | { t: "circle"; c: P; r: number; w: number; fill: boolean }
  | { t: "arc"; a: P; m: P; b: P; w: number }
  | { t: "poly"; pts: P[]; w: number; fill: boolean; closed: boolean }
  | { t: "text"; at: P; s: string; size: number; anchor: "start" | "middle" | "end" };

/** A primitive with its own colours (`ink` stroke, `paint` fill), else the view's. */
export type Shape = Prim & { ink?: string; paint?: string };

export interface HoleModel { id: string; x: number; y: number; group: string; net: string | null }
export interface BoardModel { id: string; kind: "full" | "half" | "mini"; x: number; y: number; w: number; h: number; split_rails: boolean; origin: Origin; holes: HoleModel[] }
export interface PinModel { num: string; name: string; x: number; y: number; hole: string | null; net: string | null }
export interface PartModel { reference: string; part: string; name: string; value: string; x: number; y: number; rot: number; origin: Origin; edited: Origin | null; body: Shape[]; pins: PinModel[]; bounds: [number, number, number, number] }
export interface WireModel { id: string; a: P; b: P; from: string; to: string; color: string; origin: Origin; net: string | null }
export interface RatModel { net: string; a: P; b: P }
export interface BreadboardModel { boards: BoardModel[]; parts: PartModel[]; wires: WireModel[]; ratsnest: RatModel[]; bounds: [number, number, number, number] }

export interface SymPinModel { num: string; name: string; at: P; inner: P; net: string | null }
export interface SymbolModel { reference: string; part: string; value: string; x: number; y: number; rot: number; origin: Origin; edited: Origin | null; body: Shape[]; pins: SymPinModel[]; show_pin_names: boolean; bounds: [number, number, number, number] }
export interface SchWireModel { id: string; pts: P[]; origin: Origin; net: string | null }
export interface LabelModel { id: string; net: string; at: P; pin_at: P; power: boolean; ground: boolean; origin: Origin }
export interface SchematicModel { symbols: SymbolModel[]; wires: SchWireModel[]; labels: LabelModel[]; ratsnest: RatModel[]; bounds: [number, number, number, number] }

export type Layer = "top" | "bottom";
export interface PadModel { pad: string; at: P; shape: "circle" | "rect" | "oval" | "round_rect"; size: P; rot: number; drill: number | null; layers: Layer[]; net: string | null }
export interface FootprintModel { reference: string; value: string; kicad: string; x: number; y: number; rot: number; origin: Origin; edited: Origin | null; pads: PadModel[]; silk: Prim[]; courtyard: P[]; ref_at: P }
export interface Trace { id: string; net: string; layer: Layer; w: number; pts: P[]; origin: Origin; edited?: Origin }
export interface Via { id: string; net: string; at: P; d: number; drill: number; origin: Origin }
export interface Rules { clearance: number; signal_width: number; power_width: number; via_diameter: number; via_drill: number; min_width: number; min_drill: number; min_annular: number; edge_clearance: number; mask_expansion: number }
export interface PcbModel { board: [number, number] | null; footprints: FootprintModel[]; traces: Trace[]; vias: Via[]; ratsnest: RatModel[]; rules: Rules; bounds: [number, number, number, number] }

export interface Issue { code: string; severity: "info" | "warning" | "error"; message: string; at: string[]; nets: string[]; pos?: P }
export interface Net { name: string; pins: string[]; power: boolean; voltage: number | null }

export interface CircuitPart { ref: string; part: string; value: string; origin: Origin; edited?: Origin; props?: Record<string, string> }
export interface Circuit { schema_version: number; name: string; rev: number; parts: CircuitPart[]; links: { a: string; b: string; origin: Origin }[] }

export interface Bundle {
  path: string;
  circuit: Circuit;
  breadboard: BreadboardModel;
  schematic: SchematicModel;
  pcb: PcbModel;
  erc: Issue[];
  drc: Issue[];
  origins: { text: string; counts: Record<string, Record<string, number>> };
  nets: Net[];
}

export interface CatalogEntry {
  id: string;
  name: string;
  category: string;
  category_label: string;
  prefix: string;
  description: string;
  keywords: string[];
  default_value: string;
  breadboard_friendly: boolean;
  pins: { num: string; name: string; kind: string; bb: P | null }[];
  body: Shape[];
  source: string;
}

export type Op = { op: string } & Record<string, unknown>;
export interface OpError { message: string; suggestions: string[] }
/** One op's outcome; `report` carries ERC/DRC issues, the route report, or `{ off_board: [...] }` after a PCB conversion. */
export interface OpResult { created: string[]; message: string; report?: unknown }
export interface ApplyReport { applied: number; errors: { index: number; error: OpError }[]; created: string[]; results: OpResult[]; rev: number }
export interface RouteProgress { pass: number; done: number; total: number; net: string; failed: number }
export interface RouteReport { routed: string[]; failed: string[]; passes: number; elapsed_ms: number; traces: number; vias: number; cancelled: boolean }
