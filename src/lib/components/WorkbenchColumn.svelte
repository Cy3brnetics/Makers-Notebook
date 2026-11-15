<script lang="ts">
  import { onMount } from "svelte";
  import { api, type Formatter, type Hashes, type Radix, type RegexMatch, type Transform } from "../api";
  import { app, errorText, toast, type Column , closeColumn } from "../state.svelte";

  let { column, index }: { column: Extract<Column, { kind: "workbench" }>; index: number } = $props();

  let input = $state("");
  let output = $state("");
  let tab = $state<"transform" | "hash" | "radix" | "regex" | "format">("transform");
  let hashes = $state<Hashes | null>(null);
  let radixIn = $state("0xFF");
  let radixBase = $state(0);
  let radix = $state<Radix | null>(null);
  let pattern = $state("");
  let replacement = $state("");
  let matches = $state<RegexMatch[]>([]);
  let formatters = $state<Record<Formatter, boolean> | null>(null);
  let formatter = $state<Formatter>("clang_format");
  let hint = $state("main.cpp");
  let error = $state<string | null>(null);
  let lastText: string | undefined;

  // Text sent from an editor ("Clean…") replaces the input.
  $effect(() => {
    if (column.text !== undefined && column.text !== lastText) {
      lastText = column.text;
      input = column.text;
    }
  });

  const groups: { title: string; items: [string, Transform][] }[] = [
    {
      title: "Whitespace",
      items: [
        ["Trim trailing", { op: "trim_trailing" }],
        ["Collapse blank lines", { op: "collapse_blank_lines" }],
        ["Remove empty lines", { op: "remove_empty_lines" }],
        ["Tabs → 4 spaces", { op: "tabs_to_spaces", width: 4 }],
        ["4 spaces → tabs", { op: "spaces_to_tabs", width: 4 }],
        ["Strip ANSI", { op: "strip_ansi" }],
        ["Strip invisible Unicode", { op: "strip_invisible" }],
      ],
    },
    {
      title: "Lines",
      items: [
        ["Sort A→Z", { op: "sort_lines", reverse: false, case_insensitive: true, numeric: false }],
        ["Sort Z→A", { op: "sort_lines", reverse: true, case_insensitive: true, numeric: false }],
        ["Sort numeric", { op: "sort_lines", reverse: false, case_insensitive: false, numeric: true }],
        ["Unique", { op: "unique_lines" }],
        ["Reverse", { op: "reverse_lines" }],
      ],
    },
    {
      title: "Case",
      items: (["upper", "lower", "title", "sentence", "snake", "kebab", "camel", "pascal", "constant"] as const).map(
        (c) => [c, { op: "case", case: c }] as [string, Transform],
      ),
    },
    {
      title: "Encode",
      items: [
        ["Base64 →", { op: "base64_encode" }],
        ["← Base64", { op: "base64_decode" }],
        ["Hex →", { op: "hex_encode" }],
        ["← Hex", { op: "hex_decode" }],
        ["URL →", { op: "url_encode" }],
        ["← URL", { op: "url_decode" }],
        ["Swap bytes (16-bit)", { op: "byte_swap", width: 2 }],
        ["Swap bytes (32-bit)", { op: "byte_swap", width: 4 }],
      ],
    },
  ];

  async function run(f: () => Promise<void>): Promise<void> {
    error = null;
    try {
      await f();
    } catch (e) {
      error = errorText(e);
    }
  }

  const transform = (t: Transform) => run(async () => void (output = await api.wbApply(input, t)));
  const doHash = () => run(async () => void (hashes = await api.wbHashes(input)));
  const doRadix = () => run(async () => void (radix = await api.wbRadix(radixIn, radixBase)));
  const doRegex = () => run(async () => void (matches = pattern ? await api.wbRegex(input, pattern) : []));
  const doReplace = () => run(async () => void (output = await api.wbRegexReplace(input, pattern, replacement)));
  const doFormat = () => run(async () => void (output = await api.wbFormat(input, formatter, hint)));

  function useOutput(): void {
    input = output;
    output = "";
  }

  async function copy(text: string): Promise<void> {
    await navigator.clipboard.writeText(text);
    toast("Copied", "ok", 1200);
  }

  onMount(() => {
    void api.wbFormatters().then((f) => (formatters = f)).catch(() => undefined);
  });
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} onfocusin={() => (app.focused = index)} style="--col-w: 640px">
  <header>
    <span class="name">Cleanup Workbench</span>
    <span class="spacer"></span>
    {#each ["transform", "hash", "radix", "regex", "format"] as const as t (t)}
      <button class="ghost" class:on={tab === t} onclick={() => (tab = t)}>{t}</button>
    {/each}
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body wb">
    <label class="lbl" for="wb-in-{column.id}">Input <span class="faint">{input.length} chars</span></label>
    <textarea id="wb-in-{column.id}" class="mono" bind:value={input} spellcheck="false" rows="8"></textarea>

    {#if tab === "transform"}
      {#each groups as g (g.title)}
        <div class="group">
          <span class="gt faint">{g.title}</span>
          {#each g.items as [label, t] (label)}
            <button onclick={() => transform(t)}>{label}</button>
          {/each}
        </div>
      {/each}
    {:else if tab === "hash"}
      <div class="group"><button onclick={doHash}>Hash input</button><span class="faint">MD5, SHA-256, CRC32, BLAKE3 of the UTF-8 bytes</span></div>
      {#if hashes}
        <table class="kv mono"><tbody>
          {#each Object.entries(hashes) as [k, v] (k)}
            <tr><th>{k}</th><td>{v}</td><td><button class="ghost" onclick={() => copy(v)}>copy</button></td></tr>
          {/each}
        </tbody></table>
      {/if}
    {:else if tab === "radix"}
      <div class="group">
        <input class="mono" bind:value={radixIn} onkeydown={(e) => e.key === "Enter" && doRadix()} aria-label="Number" />
        <select bind:value={radixBase} aria-label="Input base">
          <option value={0}>auto (0x, 0b, 0o)</option>
          <option value={10}>decimal</option>
          <option value={16}>hex</option>
          <option value={8}>octal</option>
          <option value={2}>binary</option>
        </select>
        <button onclick={doRadix}>Convert</button>
      </div>
      {#if radix}
        <table class="kv mono"><tbody>
          {#each Object.entries(radix) as [k, v] (k)}<tr><th>{k}</th><td>{v}</td></tr>{/each}
        </tbody></table>
      {/if}
    {:else if tab === "regex"}
      <div class="group">
        <input class="mono grow" bind:value={pattern} placeholder="pattern, e.g. ^ERR (\d+)" oninput={doRegex} aria-label="Regex" />
      </div>
      <div class="group">
        <input class="mono grow" bind:value={replacement} placeholder="replacement ($1 for groups)" aria-label="Replacement" />
        <button onclick={doReplace} disabled={!pattern}>Replace all</button>
        <button onclick={() => (output = matches.map((m) => (m.groups.length ? m.groups.join("\t") : m.text)).join("\n"))} disabled={!matches.length}>Extract</button>
      </div>
      <p class="faint">{matches.length} match{matches.length === 1 ? "" : "es"}</p>
      <div class="matches mono">
        {#each matches.slice(0, 200) as m, i (i)}
          <div><span class="faint">{m.line}:</span> {m.text}{#if m.groups.length} <span class="faint">→ {m.groups.map((g) => g ?? "∅").join(" | ")}</span>{/if}</div>
        {/each}
      </div>
    {:else}
      <div class="group">
        <select bind:value={formatter} aria-label="Formatter">
          {#each ["clang_format", "rustfmt", "ruff", "shfmt"] as const as f (f)}
            <option value={f} disabled={formatters !== null && !formatters[f]}>{f}{formatters && !formatters[f] ? " (not installed)" : ""}</option>
          {/each}
        </select>
        {#if formatter === "clang_format"}<input class="mono" bind:value={hint} aria-label="File name hint" title="Selects the language for clang-format" />{/if}
        <button onclick={doFormat}>Format</button>
      </div>
    {/if}

    {#if error}<div class="notice err">{error}</div>{/if}

    <label class="lbl" for="wb-out-{column.id}">
      Output
      <span class="spacer"></span>
      <button class="ghost" onclick={useOutput} disabled={!output}>Use as input ↑</button>
      <button class="ghost" onclick={() => copy(output)} disabled={!output}>Copy</button>
    </label>
    <textarea id="wb-out-{column.id}" class="mono" value={output} readonly rows="8"></textarea>
  </div>
</section>

<style>
  .wb {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  textarea {
    width: 100%;
    resize: vertical;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px;
    font-size: var(--code-size);
  }
  .lbl {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .group {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    align-items: center;
  }
  .gt {
    width: 80px;
    font-size: 11px;
    text-transform: uppercase;
  }
  .grow {
    flex: 1;
  }
  .on {
    color: var(--cyan);
  }
  .kv th {
    text-align: left;
    padding-right: 12px;
    color: var(--fg-dim);
    font-weight: normal;
  }
  .kv td {
    word-break: break-all;
  }
  .matches {
    max-height: 200px;
    overflow: auto;
    font-size: 12px;
  }
</style>
