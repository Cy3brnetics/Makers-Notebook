<script lang="ts">
  // Static import: a lazy chunk named "pdf-*.js" is served as application/pdf by the asset protocol.
  import { imagePdf, toBase64 } from "../pdfwriter";
  import { onDestroy, onMount, tick } from "svelte";
  import { api, type FileView, type OutlineNode, type OutlineOp } from "../api";
  import { resolveRelative } from "../markdown";
  import { contains, layout, ROW_H, type LaidOut } from "../mindmap";
  import { app, editorIsDirty, errorText, openFile, toast, type Column , closeColumn } from "../state.svelte";

  let { column, index }: { column: Extract<Column, { kind: "mindmap" }>; index: number } = $props();

  let file = $state<FileView | null>(null);
  let tree = $state<OutlineNode | null>(null);
  let folded = $state(new Set<number>());
  let selected = $state<number | null>(null);
  let zoom = $state(1);
  let pan = $state({ x: 40, y: 40 });
  let dragging = $state<number | null>(null);
  let dropTarget = $state<string | null>(null);
  let svg: SVGSVGElement | undefined = $state();
  let panning: { x: number; y: number; px: number; py: number } | null = null;
  let busy = false;

  const name = $derived(column.path.split("/").pop() ?? column.path);
  const laid = $derived(tree ? layout(tree, folded, name.replace(/\.md$/i, "")) : null);

  let thumbnails = $state<Record<string, string>>({});
  let loadId = 0;
  let pendingThumbnails = Promise.resolve();

  async function loadThumbnails(root: OutlineNode, id: number) {
    const paths = new Set(layout(root, new Set()).nodes.flatMap(n =>
      n.badges.filter(b => b.kind === "image").map(b => b.target)));
    const next: Record<string, string> = Object.create(null);
    for (const path of paths) {
      if (id !== loadId) return;
      try {
        const bytes = await api.readBytes(resolveRelative(column.path, path));
        const bitmap = await createImageBitmap(new Blob([bytes]));
        try {
          const scale = Math.min(1, 96 / Math.max(bitmap.width, bitmap.height));
          const canvas = document.createElement("canvas");
          canvas.width = Math.max(1, Math.round(bitmap.width * scale));
          canvas.height = Math.max(1, Math.round(bitmap.height * scale));
          canvas.getContext("2d")!.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
          next[path] = canvas.toDataURL();
        } finally {
          bitmap.close();
        }
      } catch {
        // Keep the image badge and its description when the attachment is missing.
      }
    }
    if (id === loadId) thumbnails = next;
  }

  async function load(): Promise<void> {
    try {
      const id = ++loadId;
      const loaded = await api.readFile(column.path);
      if (loaded.text === null) throw new Error("Not a text file.");
      const outline = await api.mdOutline(loaded.text);
      if (id !== loadId) return;
      file = loaded;
      tree = outline;
      pendingThumbnails = loadThumbnails(outline, id);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  async function edit(op: OutlineOp): Promise<void> {
    if (!file || file.text === null || busy) return;
    if (editorIsDirty(column.path)) {
      toast("Save the editor first; the mindmap would overwrite your unsaved changes.", "error");
      return;
    }
    busy = true;
    try {
      const next = await api.mdOutlineEdit(file.text, op);
      const eol = file.line_ending === "crlf" ? "crlf" : file.line_ending === "cr" ? "cr" : "lf";
      await api.writeFile(column.path, next, file.encoding, eol);
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: column.path, from: "mindmap" } }));
      selected = null;
      await load();
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      busy = false;
    }
  }

  function onChanged(e: Event): void {
    const d = (e as CustomEvent).detail;
    if (d?.path === column.path && d.from !== "mindmap") void load();
  }

  function toggleFold(line: number): void {
    const s = new Set(folded);
    if (s.has(line)) s.delete(line);
    else s.add(line);
    folded = s;
  }

  function rename(n: LaidOut): void {
    if (n.node.line === null) return;
    const t = prompt("Rename node:", n.node.text);
    if (t && t !== n.node.text) void edit({ op: "rename", line: n.node.line, text: t });
  }

  function addChild(): void {
    const t = prompt("New child node:");
    if (t) void edit({ op: "add_child", parent: selected, text: t });
  }

  function remove(): void {
    if (selected === null) return;
    if (confirm("Delete this node and everything under it?")) void edit({ op: "delete", line: selected });
  }

  function findNode(n: OutlineNode, line: number): OutlineNode | null {
    if (n.line === line) return n;
    for (const c of n.children) {
      const f = findNode(c, line);
      if (f) return f;
    }
    return null;
  }

  function drop(target: LaidOut): void {
    const src = dragging;
    dragging = null;
    dropTarget = null;
    if (src === null || !tree || target.node.line === src) return;
    const srcNode = findNode(tree, src);
    if (srcNode && target.node.line !== null && contains(srcNode, target.node.line)) {
      toast("A node cannot move into its own subtree.", "error");
      return;
    }
    void edit({ op: "move", line: src, parent: target.node.line, index: target.node.children.length });
  }

  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    const f = e.deltaY < 0 ? 1.1 : 1 / 1.1;
    const next = Math.min(3, Math.max(0.25, zoom * f));
    const r = svg!.getBoundingClientRect();
    const mx = e.clientX - r.left;
    const my = e.clientY - r.top;
    pan = { x: mx - ((mx - pan.x) * next) / zoom, y: my - ((my - pan.y) * next) / zoom };
    zoom = next;
  }

  function onDown(e: PointerEvent): void {
    if ((e.target as Element).closest(".node")) return;
    panning = { x: e.clientX, y: e.clientY, px: pan.x, py: pan.y };
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
  }
  function onMove(e: PointerEvent): void {
    if (panning) pan = { x: panning.px + e.clientX - panning.x, y: panning.py + e.clientY - panning.y };
  }
  function onUp(): void {
    panning = null;
    // A drop on a node is handled by the node; anywhere else cancels.
    setTimeout(() => {
      dragging = null;
      dropTarget = null;
    });
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Delete" && selected !== null) remove();
    else if (e.key === "Insert" || (e.key === "Tab" && !e.ctrlKey)) {
      e.preventDefault();
      addChild();
    } else if (e.key === " " && selected !== null) {
      e.preventDefault();
      toggleFold(selected);
    }
  }

  function svgText(): string {
    if (!svg) return "";
    const clone = svg.cloneNode(true) as SVGSVGElement;
    const g = clone.querySelector("g.world") as SVGGElement;
    g.setAttribute("transform", "translate(20,20)");
    clone.setAttribute("width", String((laid?.width ?? 0) + 60));
    clone.setAttribute("height", String((laid?.height ?? 0) + 60));
    clone.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    const style = document.createElementNS("http://www.w3.org/2000/svg", "style");
    style.textContent =
      "rect{fill:#18181b;stroke:#3f3f46}text{fill:#e4e4e7;font:12px sans-serif}path{fill:none;stroke:#06b6d4;stroke-opacity:.6}";
    clone.prepend(style);
    return new XMLSerializer().serializeToString(clone);
  }

  async function exportAs(kind: "svg" | "png" | "pdf"): Promise<void> {
    await pendingThumbnails;
    await tick();
    if (!svg) return;
    const text = svgText();
    const base = column.path.replace(/\.md$/i, "");
    try {
      if (kind === "svg") {
        await api.writeFile(`${base}.mindmap.svg`, text, "utf-8", "lf");
        toast(`Wrote ${base}.mindmap.svg`, "ok");
      } else {
        const img = new Image();
        img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(text);
        await img.decode();
        const c = document.createElement("canvas");
        c.width = img.width * 2;
        c.height = img.height * 2;
        const ctx = c.getContext("2d")!;
        ctx.fillStyle = "#0a0a0c";
        ctx.fillRect(0, 0, c.width, c.height);
        ctx.scale(2, 2);
        ctx.drawImage(img, 0, 0);
        // Written into the project next to the note (webview downloads are not available).
        const blob = await new Promise<Blob>((res, rej) => c.toBlob((b) => (b ? res(b) : rej("could not encode the image")), kind === "png" ? "image/png" : "image/jpeg", 0.92));
        const bytes = new Uint8Array(await blob.arrayBuffer());
        const out = kind === "png" ? bytes : imagePdf(bytes, c.width, c.height);
        await api.writeBytes(`${base}.mindmap.${kind}`, toBase64(out));
        toast(`Wrote ${base}.mindmap.${kind}`, "ok");
      }
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const edgePath = (a: LaidOut, b: LaidOut): string => {
    const x1 = a.x + a.width;
    const y1 = a.y + ROW_H / 2;
    const x2 = b.x;
    const y2 = b.y + ROW_H / 2;
    const mx = (x1 + x2) / 2;
    return `M${x1},${y1} C${mx},${y1} ${mx},${y2} ${x2},${y2}`;
  };

  onMount(() => {
    window.addEventListener("mn:file-changed", onChanged);
    void load();
  });
  onDestroy(() => {
    ++loadId;
    window.removeEventListener("mn:file-changed", onChanged);
  });
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 760px">
  <header>
    <span class="name" title={column.path}>{name} · map</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={addChild} title="Add a child to the selected node (Tab)">+ Node</button>
    <button class="ghost" onclick={remove} disabled={selected === null} title="Delete (Del)">Delete</button>
    <button class="ghost" onclick={() => { zoom = 1; pan = { x: 40, y: 40 }; }} title="Reset view">{Math.round(zoom * 100)}%</button>
    <button class="ghost" onclick={() => exportAs("svg")}>SVG</button>
    <button class="ghost" onclick={() => exportAs("png")}>PNG</button>
    <button class="ghost" onclick={() => exportAs("pdf")} title="One-page PDF (raster, 144 dpi)">PDF</button>
    <button class="ghost" onclick={() => openFile(column.path, { line: (selected ?? 0) + 1, column: 1 })} title="Open the Markdown source">Source</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="canvas" tabindex="0" onkeydown={onKey} role="tree" aria-label="Mindmap">
    {#if laid}
      <svg
        bind:this={svg}
        onwheel={onWheel}
        onpointerdown={onDown}
        onpointermove={onMove}
        onpointerup={onUp}
        role="presentation"
      >
        <g class="world" transform="translate({pan.x},{pan.y}) scale({zoom})">
          {#each laid.edges as e (e.to.key)}
            <path d={edgePath(e.from, e.to)} />
          {/each}
          {#each laid.nodes as n (n.key)}
            <g
              class="node"
              class:sel={n.node.line === selected}
              class:drop={dropTarget === n.key}
              class:done={n.node.checked === true}
              transform="translate({n.x},{n.y + 4})"
              role="treeitem"
              aria-selected={n.node.line === selected}
              tabindex="-1"
              onclick={() => (selected = n.node.line)}
              ondblclick={() => rename(n)}
              onkeydown={() => undefined}
              onpointerdown={() => (dragging = n.node.line)}
              onpointerenter={() => dragging !== null && dragging !== n.node.line && (dropTarget = n.key)}
              onpointerleave={() => dropTarget === n.key && (dropTarget = null)}
              onpointerup={() => dropTarget === n.key && drop(n)}
            >
              <rect class:dragging={dragging === n.node.line && dropTarget !== null} width={n.width} height={ROW_H - 8} rx="6" />
              <text x="10" y={(ROW_H - 8) / 2 + 4} textLength={n.label.length * 7.2} lengthAdjust="spacingAndGlyphs">{n.label}</text>
              {#each n.badges as badge}
                <g transform="translate({badge.x},3)">
                  <title>{badge.kind} · {badge.target}</title>
                  <rect width={badge.width} height="20" rx="4" style:fill={badge.kind === "part" ? "#583c1e" : badge.kind === "tag" ? "#483357" : "#234452"} />
                  {#if badge.kind === "image" && thumbnails[badge.target]}
                    <image href={thumbnails[badge.target]} width={badge.width} height="20" />
                  {:else}
                    <text x="5" y="14" style="fill:#fff" textLength={badge.width - 10} lengthAdjust="spacingAndGlyphs">{badge.kind === "image" ? "▧" : badge.label}</text>
                  {/if}
                </g>
              {/each}
              {#if n.node.children.length && n.node.line !== null}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <g class="fold" role="button" tabindex="-1" transform="translate({n.width + 4},{(ROW_H - 8) / 2})" onclick={(e) => { e.stopPropagation(); toggleFold(n.node.line!); }}>
                  <circle r="7" />
                  <text x={n.hiddenChildren > 9 ? -6 : -3} y="4">{n.hiddenChildren || "–"}</text>
                </g>
              {/if}
            </g>
          {/each}
        </g>
      </svg>
    {:else}
      <p class="faint">Loading…</p>
    {/if}
  </div>
  <footer class="faint">Drag a node onto another to move it. Double-click renames. Wheel zooms, drag the background to pan. Space folds.</footer>
</section>

<style>
  .canvas {
    flex: 1;
    min-height: 0;
    outline: none;
  }
  svg {
    width: 100%;
    height: 100%;
    cursor: grab;
    display: block;
  }
  path {
    fill: none;
    stroke: var(--cyan);
    stroke-opacity: 0.6;
    stroke-width: 1.5;
  }
  .node rect {
    fill: var(--panel-2);
    stroke: var(--border-strong);
  }
  .node text {
    fill: var(--fg);
    font: 12px var(--sans);
    pointer-events: none;
  }
  .node {
    cursor: pointer;
  }
  .node.sel rect {
    stroke: var(--cyan);
    stroke-width: 2;
  }
  .node.drop rect {
    stroke: var(--amber);
    stroke-width: 2;
  }
  .node.done text {
    fill: var(--fg-dim);
  }
  .fold circle {
    fill: var(--panel);
    stroke: var(--cyan);
  }
  .fold text {
    font-size: 9px;
    fill: var(--cyan);
  }
  footer {
    font-size: 11px;
    padding: 4px 12px;
    border-top: 1px solid var(--border);
  }
</style>
