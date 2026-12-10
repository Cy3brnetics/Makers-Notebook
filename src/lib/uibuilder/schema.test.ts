import { describe, expect, it } from "vitest";
import { bindableTypes, designOptions, esp32Pins, paramFields, parseInput, parseParam, propField, showValue } from "./schema";
import { catalog, design } from "./fixtures";

describe("ui builder props panel", () => {
  it("maps prop kinds to inputs", () => {
    const slider = catalog.components.find((c) => c.id === "slider")!;
    const f = propField(slider.props[0]);
    expect(f).toMatchObject({ name: "value", label: "Value", input: "number", bindable: ["int", "number"] });
    const variant = propField(catalog.components.find((c) => c.id === "button")!.props[1]);
    expect(variant).toMatchObject({ input: "select", options: ["primary", "danger"], bindable: ["string"] });
    expect(propField({ name: "on", kind: "bool", options: [], min: null, max: null, default: false, about: "" }).input).toBe("checkbox");
    expect(propField({ name: "c", kind: "color", options: [], min: null, max: null, default: "#ff0000", about: "" }).input).toBe("color");
    expect(propField({ name: "t", kind: "text", options: [], min: null, max: null, default: "", about: "" }).input).toBe("textarea");
    expect(propField({ name: "cols", kind: "int", options: [], min: 1, max: 6, default: 2, about: "" })).toMatchObject({ min: 1, max: 6, step: 1 });
    expect(bindableTypes("string")).toHaveLength(4);
  });

  it("parses and shows input values", () => {
    expect(parseInput({ input: "number", min: 1, max: 6 }, "9")).toBe(6);
    expect(parseInput({ input: "number" }, "")).toBeNull();
    expect(parseInput({ input: "number" }, "abc")).toBeNull();
    expect(parseInput({ input: "list" }, " a, b ,,c")).toEqual(["a", "b", "c"]);
    expect(parseInput({ input: "checkbox" }, true)).toBe(true);
    expect(showValue({ input: "list" }, ["a", "b"])).toBe("a, b");
    expect(showValue({ input: "checkbox" }, undefined)).toBe(false);
    expect(showValue({ input: "text" }, null)).toBe("");
  });

  it("builds handler forms from param specs", () => {
    const f = paramFields(catalog.handler_kinds[1]);
    expect(f).toEqual([
      { name: "pin", optional: false, type: "pin", options: [] },
      { name: "mode", optional: true, type: "enum", options: ["digital", "pwm"] },
      { name: "var", optional: true, type: "var", options: [] },
    ]);
    expect(parseParam(f[0], "4.2")).toBe(4);
    expect(parseParam(f[0], "")).toBeUndefined();
    expect(parseParam({ name: "value", optional: true, type: "any", options: [] }, "true")).toBe(true);
    expect(parseParam({ name: "value", optional: true, type: "any", options: [] }, "12")).toBe(12);
  });

  it("offers safe ESP32 pins", () => {
    const out = esp32Pins(true).map((p) => p.pin);
    expect(out).toContain(2);
    expect(out).not.toContain(6);
    expect(out).not.toContain(34);
    expect(esp32Pins(false).map((p) => p.pin)).toContain(34);
  });
});

describe("ui builder data props", () => {
  it("maps page, collection and field props to design pickers", () => {
    const P = (name: string, kind: string) => propField({ name, kind, options: [], min: null, max: null, default: "", about: "" });
    expect(P("link_to", "page").input).toBe("page");
    expect(P("columns", "fields")).toMatchObject({ input: "fields", bindable: ["string"] });
    expect(P("rows", "records")).toMatchObject({ input: "data", bindable: ["list"] });
    expect(P("record", "record").bindable).toEqual(["record"]);
    const d = { ...design(), collections: [{ name: "parts", fields: [{ name: "name", type: "text" }, { name: "qty", type: "int" }] }] };
    expect(designOptions("page", d, { id: "t", type: "data_table" })).toEqual(["main"]);
    expect(designOptions("collection", d, { id: "t", type: "data_table" })).toEqual(["parts"]);
    expect(designOptions("fields", d, { id: "t", type: "data_table", props: { collection: "parts" } })).toEqual(["name", "qty"]);
    expect(designOptions("fields", d, { id: "t", type: "data_table" })).toEqual([]);
    expect(parseInput({ input: "fields" }, "name, qty")).toEqual(["name", "qty"]);
    expect(parseParam({ name: "params", optional: true, type: "mapping", options: [] }, '{"id": "sel"}')).toEqual({ id: "sel" });
    expect(parseParam({ name: "params", optional: true, type: "mapping", options: [] }, "[1]")).toBeUndefined();
  });
});
