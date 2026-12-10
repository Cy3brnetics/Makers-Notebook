// Turns the catalog's prop specs and handler param specs into form fields,
// and form input back into typed values. Pure, so it is unit-tested.

import type { Design, HandlerKind, Json, PropSpec, StateType, UiNode } from "./types";

/** Inputs; page/collection/field pick from the design, pages/fields are lists of those, data = bind only. */
export type FieldInput = "text" | "textarea" | "number" | "checkbox" | "select" | "color" | "list" | "page" | "pages" | "collection" | "field" | "fields" | "data";

export interface Field {
  name: string;
  label: string;
  input: FieldInput;
  options: string[];
  min?: number;
  max?: number;
  step?: number;
  help: string;
  default: Json;
  /** State types this prop can be bound to. */
  bindable: StateType[];
}

const label = (name: string) => name.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());

/** Which state types may feed a prop of this kind (mirrors ops::binding_fits). */
export function bindableTypes(kind: string): StateType[] {
  switch (kind) {
    case "bool":
      return ["bool"];
    case "number":
    case "int":
      return ["int", "number"];
    case "list":
    case "icon":
    case "enum":
    case "color":
    case "page":
    case "pages":
    case "field":
    case "fields":
    case "collection":
      return ["string"];
    case "records":
      return ["list"];
    case "record":
      return ["record"];
    default:
      return ["bool", "int", "number", "string"];
  }
}

/** Options for design-dependent inputs: pages, collections, the node's collection fields. */
export function designOptions(input: FieldInput, d: Design, node: UiNode): string[] {
  if (input === "page" || input === "pages") return d.pages.map((p) => p.id);
  if (input === "collection") return (d.collections ?? []).map((c) => c.name);
  if (input === "field" || input === "fields") {
    const coll = node.props?.collection;
    const c = (d.collections ?? []).find((x) => x.name === coll);
    return c ? c.fields.map((f) => f.name) : [];
  }
  return [];
}

export function propField(p: PropSpec): Field {
  const base = { name: p.name, label: label(p.name), options: [] as string[], help: p.about, default: p.default, bindable: bindableTypes(p.kind) };
  switch (p.kind) {
    case "bool":
      return { ...base, input: "checkbox" };
    case "number":
    case "int":
      return { ...base, input: "number", min: p.min ?? undefined, max: p.max ?? undefined, step: p.kind === "int" ? 1 : undefined };
    case "enum":
    case "icon":
      return { ...base, input: "select", options: p.options };
    case "color":
      return { ...base, input: "color" };
    case "list":
      return { ...base, input: "list" };
    case "page":
    case "pages":
    case "collection":
    case "field":
    case "fields":
      return { ...base, input: p.kind };
    case "records":
    case "record":
      return { ...base, input: "data" };
    case "text":
      return { ...base, input: "textarea" };
    default:
      return { ...base, input: "text" };
  }
}

/** Form value → JSON value for a prop; `null` means "back to the default". */
export function parseInput(f: Pick<Field, "input" | "min" | "max">, raw: string | boolean): Json {
  switch (f.input) {
    case "checkbox":
      return raw === true || raw === "true";
    case "number": {
      if (raw === "") return null;
      let n = Number(raw);
      if (!Number.isFinite(n)) return null;
      if (f.min !== undefined) n = Math.max(f.min, n);
      if (f.max !== undefined) n = Math.min(f.max, n);
      return n;
    }
    case "list":
    case "pages":
    case "fields":
      return String(raw)
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    default:
      return String(raw);
  }
}

/** JSON value → what the input shows. */
export function showValue(f: Pick<Field, "input">, v: Json | undefined): string | boolean {
  if (f.input === "checkbox") return v === true;
  if (v === null || v === undefined) return "";
  if (Array.isArray(v)) return v.join(", ");
  return String(v);
}

export interface ParamField {
  name: string;
  optional: boolean;
  /** var | page | handler | pin | collection | mapping | int | number | string | any | map | enum */
  type: string;
  options: string[];
}

/** "pin:pin", "mode?:enum(digital,pwm)" → fields for the handler form. */
export function paramFields(k: HandlerKind): ParamField[] {
  return k.params.map((s) => {
    const i = s.indexOf(":");
    const rawName = i < 0 ? s : s.slice(0, i);
    const ty = i < 0 ? "string" : s.slice(i + 1);
    const optional = rawName.endsWith("?");
    const m = /^enum\((.*)\)$/.exec(ty);
    return { name: rawName.replace(/\?$/, ""), optional, type: m ? "enum" : ty, options: m ? m[1].split(",").map((x) => x.trim()) : [] };
  });
}

/** Parse a handler param from its form input. */
export function parseParam(p: ParamField, raw: string): Json | undefined {
  if (raw.trim() === "") return undefined;
  switch (p.type) {
    case "pin":
    case "int": {
      const n = Math.round(Number(raw));
      return Number.isFinite(n) ? n : undefined;
    }
    case "number": {
      const n = Number(raw);
      return Number.isFinite(n) ? n : undefined;
    }
    case "mapping": {
      try {
        const v = JSON.parse(raw) as Json;
        return v && typeof v === "object" && !Array.isArray(v) ? v : undefined;
      } catch {
        return undefined;
      }
    }
    case "any":
      if (raw === "true" || raw === "false") return raw === "true";
      if (/^-?\d+(\.\d+)?$/.test(raw.trim())) return Number(raw);
      return raw;
    default:
      return raw;
  }
}

/** ESP32 pins for the pin picker: usable, with notes; input-only ones only for reads. */
export function esp32Pins(forOutput: boolean): { pin: number; note: string }[] {
  const out: { pin: number; note: string }[] = [];
  for (let p = 0; p <= 39; p++) {
    if (p >= 6 && p <= 11) continue; // flash
    if ([20, 24, 28, 29, 30, 31].includes(p)) continue; // not on the ESP32
    const inputOnly = p >= 34;
    if (forOutput && inputOnly) continue;
    const note = p === 2 ? "on-board LED (most dev boards)" : p === 0 ? "boot button; avoid" : [1, 3].includes(p) ? "serial TX/RX; avoid" : inputOnly ? "input only, ADC1" : [32, 33].includes(p) ? "ADC1" : [12].includes(p) ? "boot strap; careful" : "";
    out.push({ pin: p, note });
  }
  return out;
}
