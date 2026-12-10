// The UI builder's design document and catalog, as the Rust crate
// `mn-uibuilder` serialises them (see docs/ui-builder.md).

export type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

export interface UiNode {
  id: string;
  type: string;
  props?: Record<string, Json>;
  /** Style tokens only: gap, padding, align, justify, width, bg, fg, size, border. */
  style?: Record<string, string>;
  children?: UiNode[];
  /** Breakpoint (sm | md | lg) → overrides: direction, columns, hidden, size, width, gap (tokens). */
  responsive?: Record<string, Record<string, string>>;
  /** prop → state variable */
  bindings?: Record<string, string>;
  /** event → handler id */
  events?: Record<string, string>;
}

export interface UiPage {
  id: string;
  title: string;
  /** Route, e.g. "/about" or "/items/:id"; "" = "/" for the first page, "/<id>" otherwise. */
  path?: string;
  /** Wrapped in the layout shell (default true). */
  layout?: boolean;
  description?: string;
  /** Left out of navbars/tab bars that list every page. */
  hidden?: boolean;
  root: UiNode;
}

export interface Field {
  name: string;
  type: string;
  label?: string;
  required?: boolean;
  min?: number;
  max?: number;
  options?: string[];
  ref?: string;
}

export interface Collection {
  name: string;
  label?: string;
  fields: Field[];
  seed?: Record<string, Json>[];
}

export type StateType = "bool" | "int" | "number" | "string" | "list" | "record";

export interface StateVar {
  name: string;
  type: StateType;
  default: Json;
}

export interface Handler {
  id: string;
  kind: string;
  params: Record<string, Json>;
}

export interface Theme {
  preset: string;
  /** light | dark | auto; "" = the preset's own */
  mode?: string;
  /** brand preset: 0-360 */
  hue?: number;
  accent?: string;
  radius: string;
  font: string;
}

export interface Settings {
  poll_ms: number;
  api_base?: string;
  hostname?: string;
  site_url?: string;
  description?: string;
  out?: Record<string, string>;
}

export interface Design {
  schema_version: number;
  name: string;
  target: string;
  /** node-express | python-fastapi | rust-axum | "" */
  backend?: string;
  theme: Theme;
  settings: Settings;
  state: StateVar[];
  handlers: Handler[];
  collections?: Collection[];
  /** header | sidebar | footer → slot root node */
  shell?: Record<string, UiNode>;
  pages: UiPage[];
}

export interface PropSpec {
  name: string;
  /** string | text | number | int | bool | color | list | icon | enum */
  kind: string;
  options: string[];
  min: number | null;
  max: number | null;
  default: Json;
  about: string;
}

export interface Component {
  id: string;
  title: string;
  group: string;
  about: string;
  container: boolean;
  props: PropSpec[];
  value: string;
  events: string[];
  targets: string[];
  a11y: string;
}

export interface TargetInfo {
  id: string;
  title: string;
  /** website | webapp | app | device | backend */
  family: string;
  pairs: boolean;
  about: string;
  verified: string;
  device: boolean;
}

export interface HandlerKind {
  kind: string;
  about: string;
  /** "name:type"; optional names end in "?" */
  params: string[];
}

export interface Catalog {
  components: Component[];
  targets: TargetInfo[];
  style: [string, string[]][];
  themes: string[];
  radii: string[];
  fonts: string[];
  icons: string[];
  handler_kinds: HandlerKind[];
  state_types: StateType[];
  backends: string[];
  domains: [string, string][];
  modes: string[];
  field_types: string[];
  breakpoints: string[];
  responsive: [string, string[]][];
  slots: string[];
}

export interface Problem {
  severity: "error" | "warning";
  at: string;
  message: string;
}

export interface Starter {
  id: string;
  /** website | webapp | app | device */
  domain: string;
  title: string;
  about: string;
  design: Design;
}

export interface FilePlan {
  path: string;
  status: "new" | "changed" | "unchanged" | "kept";
  old: string | null;
  new: string;
  kept_regions: string[];
  orphans: Record<string, string>;
}

export interface Plan {
  target: string;
  out_dir: string;
  files: FilePlan[];
  problems: Problem[];
  notes: string[];
}

export interface ApplyReport {
  design: Design;
  errors: [number, string][];
  created: [number, string][];
  problems: Problem[];
}

/** The same JSON ops the Rust crate and the AI use. */
export type Op =
  | { op: "add_node"; parent: string; type: string; index?: number; props?: Record<string, Json>; id?: string }
  | { op: "remove_node"; id: string }
  | { op: "move_node"; id: string; parent: string; index?: number }
  | { op: "duplicate_node"; id: string }
  | { op: "set_prop"; id: string; prop: string; value: Json }
  | { op: "set_style"; id: string; key: string; value: string }
  | { op: "bind"; id: string; prop: string; var: string }
  | { op: "add_state"; name: string; type: StateType; default?: Json }
  | { op: "remove_state"; name: string }
  | { op: "add_handler"; kind: string; params: Record<string, Json>; id?: string }
  | { op: "remove_handler"; id: string }
  | { op: "connect"; id: string; event: string; handler: string }
  | { op: "add_page"; title: string; id?: string }
  | { op: "remove_page"; id: string }
  | { op: "set_page"; id: string; title?: string; path?: string; layout?: boolean; description?: string; hidden?: boolean }
  | { op: "set_shell"; slot: string; enabled: boolean }
  | { op: "set_responsive"; id: string; bp: string; key: string; value: string }
  | { op: "add_collection"; name: string; label?: string; fields: Field[] }
  | { op: "remove_collection"; name: string }
  | { op: "add_field"; collection: string; field: Field }
  | { op: "remove_field"; collection: string; name: string }
  | { op: "set_seed"; collection: string; records: Record<string, Json>[] }
  | { op: "set_theme"; preset?: string; mode?: string; hue?: number; accent?: string; radius?: string; font?: string }
  | { op: "set_target"; target: string }
  | { op: "set_backend"; backend: string };
