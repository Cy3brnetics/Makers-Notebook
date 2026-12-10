// Small catalog and design fixtures for the UI builder tests.
import type { Catalog, Component, Design, PropSpec } from "./types";

const prop = (name: string, kind: string, def: PropSpec["default"], extra: Partial<PropSpec> = {}): PropSpec => ({ name, kind, options: [], min: null, max: null, default: def, about: "", ...extra });
const comp = (id: string, container: boolean, props: PropSpec[], events: string[] = [], value = ""): Component => ({ id, title: id, group: container ? "Layout" : "Input", about: "", container, props, value, events, targets: ["html"], a11y: "" });

export const catalog: Catalog = {
  components: [
    comp("page", true, [prop("title", "string", "Main")]),
    comp("slot", true, []),
    comp("stack", true, [prop("direction", "enum", "column", { options: ["column", "row"] })]),
    comp("button", false, [prop("label", "string", "Button"), prop("variant", "enum", "primary", { options: ["primary", "danger"] })], ["click"]),
    comp("slider", false, [prop("value", "number", 50), prop("min", "number", 0), prop("max", "number", 100)], ["change"], "value"),
    comp("text", false, [prop("text", "text", "Some text")]),
  ],
  targets: [],
  style: [
    ["gap", ["none", "sm", "md"]],
    ["width", ["fill", "hug"]],
  ],
  themes: ["dark"],
  radii: ["md"],
  fonts: ["system"],
  icons: [],
  handler_kinds: [
    { kind: "set_state", about: "", params: ["var:var", "op?:enum(set,toggle)"] },
    { kind: "gpio_write", about: "", params: ["pin:pin", "mode?:enum(digital,pwm)", "var?:var"] },
  ],
  state_types: ["bool", "int", "number", "string", "list", "record"],
  backends: ["node-express", "python-fastapi", "rust-axum"],
  domains: [
    ["website", "Website"],
    ["webapp", "Web app"],
  ],
  modes: ["light", "dark", "auto"],
  field_types: ["text", "int", "enum"],
  breakpoints: ["sm", "md", "lg"],
  responsive: [
    ["direction", ["row", "column"]],
    ["columns", ["1", "2", "3"]],
  ],
  slots: ["header", "sidebar", "footer"],
};

export function design(): Design {
  return {
    schema_version: 1,
    name: "t",
    target: "html",
    theme: { preset: "dark", radius: "md", font: "system" },
    settings: { poll_ms: 1000 },
    state: [],
    handlers: [],
    pages: [{ id: "main", title: "Main", root: { id: "page_1", type: "page" } }],
  };
}
