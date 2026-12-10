// "Who changed this": a gutter marker per changed range, coloured by the
// agent that last changed the lines (signed provenance), with a tooltip
// (display name, model, run, commit, signature state). Off until the user
// turns it on from the editor menu; the spans come from `provenance_who_changed`.
import { RangeSet, StateEffect, StateField, type Extension } from "@codemirror/state";
import { EditorView, gutter, GutterMarker } from "@codemirror/view";
import { agentHue, spanTitle, type Span } from "../provapi";

export const setSpans = StateEffect.define<Span[] | null>();

class Mark extends GutterMarker {
  constructor(readonly span: Span, readonly first: boolean) {
    super();
  }
  eq(o: Mark): boolean {
    return o.span === this.span && o.first === this.first;
  }
  toDOM(): Node {
    const el = document.createElement("div");
    const b = this.span.by;
    el.className = "mn-who" + (b.signature === "invalid" ? " bad" : "") + (b.agent_id ? "" : " none");
    el.style.setProperty("--who-h", String(agentHue(b.agent_id)));
    el.title = spanTitle(this.span);
    if (this.first && b.agent_id) el.textContent = b.agent_id.startsWith("human/") ? "✋" : "🤖";
    return el;
  }
}

/** Gutter markers for spans over a document with `lines` lines (pure, for tests). */
export function markersFor(spans: Span[], lines: number): { line: number; span: Span; first: boolean }[] {
  const out: { line: number; span: Span; first: boolean }[] = [];
  for (const s of spans) for (let l = Math.max(1, s.start); l <= Math.min(lines, s.end); l++) out.push({ line: l, span: s, first: l === s.start });
  return out;
}

const field = StateField.define<Span[] | null>({
  create: () => null,
  update(v, tr) {
    for (const e of tr.effects) if (e.is(setSpans)) return e.value;
    return v;
  },
});

/** The overlay (inert while no spans are set). Clicking a marker calls `onOpen` (the run link). */
export function whoChanged(onOpen?: (s: Span) => void): Extension {
  return [
    field,
    gutter({
      class: "mn-who-gutter",
      domEventHandlers: {
        mousedown(view, block) {
          const spans = view.state.field(field);
          const line = view.state.doc.lineAt(block.from).number;
          const s = spans?.find((x) => x.start <= line && line <= x.end);
          if (s && onOpen) onOpen(s);
          return !!s;
        },
      },
      markers: (view) => {
        const spans = view.state.field(field);
        if (!spans) return RangeSet.empty;
        const doc = view.state.doc;
        return RangeSet.of(markersFor(spans, doc.lines).map((m) => new Mark(m.span, m.first).range(doc.line(m.line).from)), true);
      },
    }),
    EditorView.baseTheme({
      ".mn-who-gutter .mn-who": { width: "14px", fontSize: "9px", lineHeight: "inherit", textAlign: "center", borderLeft: "3px solid hsl(var(--who-h) 55% 55%)" },
      ".mn-who-gutter .mn-who.none": { borderLeft: "3px dashed #8886" },
      ".mn-who-gutter .mn-who.bad": { borderLeft: "3px solid red" },
    }),
  ];
}

export function showWhoChanged(view: EditorView, spans: Span[] | null): void {
  view.dispatch({ effects: setSpans.of(spans) });
}
