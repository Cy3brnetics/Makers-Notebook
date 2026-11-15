// Ghost text for CodeMirror 6: a translucent suggestion at the cursor.
// Tab accepts, Escape dismisses, Ctrl+Right accepts one word.
import { Prec, StateEffect, StateField, type Extension } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, WidgetType, keymap, type ViewUpdate } from "@codemirror/view";
import { GhostScheduler, nextWord, typeThrough, type GhostOptions } from "./ghostcore";

interface Ghost {
  pos: number;
  text: string;
}

const setGhost = StateEffect.define<Ghost | null>();

class GhostWidget extends WidgetType {
  constructor(readonly text: string) {
    super();
  }
  eq(other: GhostWidget): boolean {
    return other.text === this.text;
  }
  toDOM(): HTMLElement {
    const s = document.createElement("span");
    s.className = "cm-mn-ghost";
    s.textContent = this.text;
    s.setAttribute("aria-hidden", "true");
    return s;
  }
  ignoreEvent(): boolean {
    return true;
  }
}

const ghostField = StateField.define<Ghost | null>({
  create: () => null,
  update(g, tr) {
    for (const e of tr.effects) if (e.is(setGhost)) return e.value;
    if (!g) return null;
    if (tr.docChanged) {
      // Typing the start of the suggestion keeps the rest of it.
      let inserted = "";
      let simple = true;
      tr.changes.iterChanges((fromA, toA, _fromB, _toB, ins) => {
        if (fromA !== g.pos || toA !== fromA) simple = false;
        inserted += ins.toString();
      });
      const rest = simple ? typeThrough(g.text, inserted) : null;
      return rest ? { pos: g.pos + inserted.length, text: rest } : null;
    }
    return tr.selection ? null : g;
  },
  provide: (f) =>
    EditorView.decorations.from(f, (g) =>
      g ? Decoration.set([Decoration.widget({ widget: new GhostWidget(g.text), side: 1 }).range(g.pos)]) : Decoration.none,
    ),
});

function insert(view: EditorView, g: Ghost, text: string): boolean {
  view.dispatch({
    changes: { from: g.pos, insert: text },
    selection: { anchor: g.pos + text.length },
    userEvent: "input.complete",
    scrollIntoView: true,
  });
  return true;
}

const ghostKeys = Prec.highest(
  keymap.of([
    {
      key: "Tab",
      run: (view) => {
        const g = view.state.field(ghostField, false);
        return g ? insert(view, g, g.text) : false;
      },
    },
    {
      key: "Ctrl-ArrowRight",
      mac: "Alt-ArrowRight",
      run: (view) => {
        const g = view.state.field(ghostField, false);
        return g ? insert(view, g, nextWord(g.text)) : false;
      },
    },
    {
      key: "Escape",
      run: (view) => {
        if (!view.state.field(ghostField, false)) return false;
        view.dispatch({ effects: setGhost.of(null) });
        return true;
      },
    },
  ]),
);

const ghostTheme = EditorView.baseTheme({
  ".cm-mn-ghost": { opacity: "0.45", fontStyle: "italic", whiteSpace: "pre-wrap" },
});

// Context sent around the cursor; the backend trims again at line boundaries.
const BEFORE = 8000;
const AFTER = 2000;

export function ghostText(o: GhostOptions): Extension {
  const plugin = ViewPlugin.fromClass(
    class {
      readonly sched: GhostScheduler;
      constructor(readonly view: EditorView) {
        this.sched = new GhostScheduler(o, (text) => {
          const sel = view.state.selection.main;
          if (!sel.empty || !view.hasFocus) return;
          view.dispatch({ effects: setGhost.of({ pos: sel.head, text }) });
        });
      }
      update(u: ViewUpdate): void {
        if (u.docChanged) {
          const typed = u.transactions.some((t) => t.isUserEvent("input") || t.isUserEvent("delete"));
          // Typing through a suggestion keeps it; a reload from disk is not typing.
          if (!typed || u.state.field(ghostField) || !u.state.selection.main.empty) return this.sched.stop();
          this.sched.typed(() => {
            const s = this.view.state;
            const m = s.selection.main;
            if (!m.empty) return null;
            return { prefix: s.sliceDoc(Math.max(0, m.head - BEFORE), m.head), suffix: s.sliceDoc(m.head, Math.min(s.doc.length, m.head + AFTER)) };
          });
        } else if (u.selectionSet || (u.focusChanged && !u.view.hasFocus)) {
          this.sched.stop();
        }
      }
      destroy(): void {
        this.sched.stop();
      }
    },
  );
  return [ghostField, plugin, ghostKeys, ghostTheme];
}
