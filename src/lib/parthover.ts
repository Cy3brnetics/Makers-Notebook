// Hover cards for `@part-sku(SKU)` in Markdown notes: stock, location, datasheet.
import { hoverTooltip, type Tooltip } from "@codemirror/view";
import type { Extension } from "@codemirror/state";
import { invApi, qty } from "./invapi";

const REF = /@part-sku\(\s*([^),]+?)\s*(?:,[^)]*)?\)/g;

/** The SKU referenced at `pos` within `line` (offsets relative to the line), or null. */
export function skuAt(line: string, pos: number): { sku: string; from: number; to: number } | null {
  for (const m of line.matchAll(REF)) {
    const from = m.index ?? 0;
    const to = from + m[0].length;
    if (pos >= from && pos <= to) return { sku: m[1].trim(), from, to };
  }
  return null;
}

export function partHover(): Extension {
  return hoverTooltip(async (view, pos): Promise<Tooltip | null> => {
    const line = view.state.doc.lineAt(pos);
    const hit = skuAt(line.text, pos - line.from);
    if (!hit) return null;
    let html: string;
    try {
      const [r] = await invApi.refs(`@part-sku(${hit.sku})`);
      if (!r?.found) html = `<b>${esc(hit.sku)}</b><br><span class="bad">Not in the stockroom.</span>`;
      else {
        const s = r.stock;
        const p = s.part;
        html = `<b>${esc(p.sku)}</b> ${esc(p.name)}<br>${esc([p.value_text, p.package, p.mpn].filter(Boolean).join(" · "))}<br>`
          + `<b>${qty(s.available)}</b> available (${qty(s.on_hand)} on hand, ${qty(s.reserved)} reserved)`
          + (s.locations.length ? `<br>${esc(s.locations.join(", "))}` : "")
          + (p.lifecycle !== "active" ? `<br><span class="bad">${esc(p.lifecycle.toUpperCase())}</span>` : "")
          + (p.datasheet_url ? `<br><span class="faint">${esc(p.datasheet_url)}</span>` : "");
      }
    } catch {
      return null;
    }
    return {
      pos: line.from + hit.from,
      end: line.from + hit.to,
      above: true,
      create: () => {
        const dom = document.createElement("div");
        dom.className = "cm-mn-part";
        dom.style.padding = "4px 8px";
        dom.style.fontSize = "12px";
        dom.innerHTML = html;
        return { dom };
      },
    };
  });
}

function esc(s: string): string {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
}
