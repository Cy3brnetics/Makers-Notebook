<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import type { EditorView } from "@codemirror/view";
  import { api } from "../api";
  import { createEditor } from "../editor";
  import { errorText } from "../state.svelte";

  // Per-project scratchpad, autosaved to .maker/scratchpad.md.
  const PATH = ".maker/scratchpad.md";
  let host: HTMLDivElement | undefined = $state();
  let view: EditorView | null = null;
  let status = $state("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending: string | null = null;

  async function save(): Promise<void> {
    if (pending === null) return;
    const text = pending;
    pending = null;
    try {
      await api.writeFile(PATH, text, "utf-8", "lf");
      status = "saved";
    } catch (e) {
      status = `not saved: ${errorText(e)}`;
    }
  }

  onMount(async () => {
    let text = "";
    try {
      const f = await api.readFile(PATH);
      text = f.text ?? "";
    } catch {
      await api.createFile(PATH).catch(() => undefined);
    }
    if (!host) return;
    view = createEditor({
      doc: text,
      language: "markdown",
      parent: host,
      onChange: (doc) => {
        pending = doc;
        status = "editing…";
        clearTimeout(timer);
        timer = setTimeout(save, 600);
      },
    }).view;
  });

  onDestroy(() => {
    clearTimeout(timer);
    void save();
    view?.destroy();
  });
</script>

<div class="notes">
  <div class="host" bind:this={host}></div>
  <span class="status faint mono">{status || PATH}</span>
</div>

<style>
  .notes {
    position: relative;
    height: 100%;
  }
  .host {
    height: 100%;
  }
  .host :global(.cm-editor) {
    height: 100%;
  }
  .status {
    position: absolute;
    right: 10px;
    bottom: 4px;
    font-size: 10px;
    pointer-events: none;
  }
</style>
