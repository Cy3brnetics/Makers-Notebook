<script lang="ts">
  import { onMount } from "svelte";
  import { api, type Rendered, type TemplateInfo } from "../api";
  import { app, errorText, openFile, toast , closeColumn } from "../state.svelte";

  let { index }: { index: number } = $props();

  let list = $state<TemplateInfo[]>([]);
  let current = $state<string>("");
  let source = $state("");
  let inputs = $state<Record<string, unknown>>({});
  let result = $state<Rendered | null>(null);
  let error = $state<{ message: string; line: number | null } | null>(null);
  let outPath = $state("docs/report.md");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let seq = 0;
  let selection = 0;
  let loading = $state(false);

  async function loadList(): Promise<void> {
    try {
      list = await api.tplList();
      if (!current && list.length) await pick(list[0].id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function pick(id: string): Promise<void> {
    const request = ++selection;
    ++seq;
    clearTimeout(timer);
    loading = true;
    error = null;
    result = null;
    fields = [];
    source = "";
    current = id;
    inputs = {};
    try {
      const next = await api.tplSource(id);
      if (request !== selection) return;
      source = next;
    } catch (e) {
      if (request === selection) error = { message: errorText(e), line: null };
      return;
    } finally {
      if (request === selection) loading = false;
    }
    outPath = `docs/${id.split("/").pop()!.replace(/\.(j2|jinja)$/, "")}${id.endsWith(".md") || id.includes("/") ? "" : ".md"}`;
    preview();
  }

  /** Dry run: renders without sending AI calls, and reports form fields. */
  function preview(): void {
    clearTimeout(timer);
    const my = ++seq;
    timer = setTimeout(async () => {
      try {
        const r = await api.tplRender(source, $state.snapshot(inputs), true);
        if (my !== seq) return;
        if ("Ok" in r) {
          result = r.Ok;
          error = null;
          // Seed inputs with defaults so the form shows them.
          for (const f of r.Ok.fields) if (!(f.name in inputs)) inputs[f.name] = f.default ?? "";
        } else {
          error = r.Err;
        }
      } catch (e) {
        if (my !== seq) return;
        error = { message: errorText(e), line: null };
      }
    }, 200);
  }

  // Fields come from the first dry run; later dry runs (with inputs filled)
  // report none, so keep the last non-empty set.
  let fields = $state<Rendered["fields"]>([]);
  $effect(() => {
    if (result?.fields.length) fields = result.fields;
  });

  async function renderAndSave(): Promise<void> {
    try {
      const r = await api.tplRender(source, $state.snapshot(inputs), false);
      if ("Err" in r) {
        error = r.Err;
        return;
      }
      await api.createFile(outPath).catch(() => undefined);
      await api.writeFile(outPath, r.Ok.output, "utf-8", "lf");
      toast(`Wrote ${outPath}`, "ok");
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: outPath, from: "templates" } }));
      openFile(outPath);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveTemplate(): Promise<void> {
    const n = prompt("Save as project template (in .maker/templates/):", current.includes("/") ? current.split("/").pop() : `${current}.md.j2`);
    if (!n) return;
    const path = `.maker/templates/${n}`;
    try {
      await api.createFile(path).catch(() => undefined);
      await api.writeFile(path, source, "utf-8", "lf");
      toast(`Saved ${path}`, "ok");
      current = path;
      await loadList();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const str = (v: unknown) => (v === null || v === undefined ? "" : String(v));

  onMount(loadList);
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 820px">
  <header>
    <span class="name">Templates</span>
    <select value={current} onchange={(e) => pick((e.target as HTMLSelectElement).value)} aria-label="Template">
      {#each list as t (t.id)}<option value={t.id}>{t.builtin ? "" : "★ "}{t.title}</option>{/each}
    </select>
    <span class="spacer"></span>
    <button class="ghost" onclick={saveTemplate} title="Save the edited source into .maker/templates/">Save template</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body tp">
    <div class="left">
      <label class="lbl" for="tpl-src">Source <span class="faint">MiniJinja · input.x | prompt(…) · file.read · files.match · ai.prompt</span></label>
      <textarea id="tpl-src" class="mono" bind:value={source} oninput={preview} spellcheck="false"></textarea>
      {#if error}<div class="notice err">{error.line ? `Line ${error.line}: ` : ""}{error.message}</div>{/if}
    </div>
    <div class="right">
      {#if fields.length}
        <h4>Inputs</h4>
        <form class="form" onsubmit={(e) => e.preventDefault()}>
          {#each fields as f (f.name)}
            <label>
              <span>{f.label}</span>
              {#if f.choices}
                <select value={str(inputs[f.name])} onchange={(e) => { const c = f.choices!.find((x) => String(x) === (e.target as HTMLSelectElement).value); inputs[f.name] = c ?? ""; preview(); }}>
                  {#each f.choices as c (String(c))}<option value={String(c)}>{String(c)}</option>{/each}
                </select>
              {:else if typeof f.default === "boolean"}
                <input type="checkbox" checked={inputs[f.name] === true} onchange={(e) => { inputs[f.name] = e.currentTarget.checked; preview(); }} />
              {:else if typeof f.default === "number"}
                <input type="number" step="any" value={str(inputs[f.name])} oninput={(e) => { inputs[f.name] = e.currentTarget.value === "" ? null : e.currentTarget.valueAsNumber; preview(); }} />
              {:else if str(f.default).includes("\n") || /one per line|procedure|notes/i.test(f.label)}
                <textarea rows="3" value={str(inputs[f.name])} oninput={(e) => { inputs[f.name] = (e.target as HTMLTextAreaElement).value; preview(); }}></textarea>
              {:else}
                <input value={str(inputs[f.name])} oninput={(e) => { inputs[f.name] = e.currentTarget.value; preview(); }} />
              {/if}
            </label>
          {/each}
        </form>
      {/if}
      {#if result}
        <div class="meta faint">
          {#if result.files_read.length}Reads: {#each result.files_read as f (f)}<button class="link mono" onclick={() => openFile(f)}>{f}</button> {/each}<br />{/if}
          {#if result.ai_calls.length}AI calls: {result.ai_calls.length} · ~{result.estimated_tokens} input tokens (estimate, 4 chars/token) · provider: {result.ai_calls[0].provider}{/if}
        </div>
        <h4>Preview <span class="faint">(dry run: AI calls are not sent)</span></h4>
        <pre class="mono out">{result.output}</pre>
      {/if}
      <div class="save">
        <input class="mono" bind:value={outPath} aria-label="Output path" />
        <button onclick={renderAndSave} disabled={loading || !!error || !current}>Render & save</button>
      </div>
    </div>
  </div>
</section>

<style>
  .tp {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
    min-height: 0;
  }
  .left,
  .right {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  textarea {
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px;
    font-size: 12px;
    resize: vertical;
  }
  #tpl-src {
    flex: 1;
    min-height: 420px;
  }
  .lbl {
    font-size: 12px;
    color: var(--fg-dim);
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .form label {
    display: grid;
    grid-template-columns: 140px 1fr;
    gap: 6px;
    align-items: start;
    font-size: 12px;
  }
  .out {
    white-space: pre-wrap;
    font-size: 12px;
    background: var(--panel);
    padding: 8px;
    border: 1px solid var(--border);
    max-height: 50vh;
    overflow: auto;
  }
  .meta {
    font-size: 11px;
  }
  .link {
    min-height: 0;
    padding: 0 3px;
    border: none;
    background: transparent;
    color: var(--cyan);
    font-size: 11px;
  }
  .save {
    display: flex;
    gap: 6px;
  }
  .save input {
    flex: 1;
  }
  h4 {
    margin: 8px 0 2px;
    font-size: 12px;
    color: var(--fg-dim);
  }
</style>
