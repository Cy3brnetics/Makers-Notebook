<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";
  import { errorText } from "../state.svelte";
  import { current, design } from "../design.svelte";

  // Host shell in the project folder. Closing the tab ends the shell.
  let { visible }: { visible: boolean } = $props();

  let el: HTMLDivElement | undefined = $state();
  let term: Terminal | null = null;
  let fit: FitAddon | null = null;
  let id: number | null = null;
  let ro: ResizeObserver | null = null;
  let unlisten: Promise<UnlistenFn> | null = null;
  let ended = $state(false);

  function decode(b64: string): Uint8Array {
    const s = atob(b64);
    const out = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
    return out;
  }

  // Fitting while hidden (display: none) yields a 0x0 terminal; only fit
  // when the panel has a size.
  function refit(): void {
    if (el && el.offsetWidth > 0 && el.offsetHeight > 0) fit?.fit();
  }

  async function start(): Promise<void> {
    if (!el) return;
    ended = false;
    term = new Terminal({
      fontFamily: '"JetBrainsMono Nerd Font", "JetBrainsMono NF", "FiraCode Nerd Font", "Symbols Nerd Font Mono", "JetBrains Mono", "Fira Code", monospace',
      fontSize: 13,
      theme: current().term,
      cursorBlink: true,
      scrollback: 5000,
    });
    fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    refit();
    const opening = term;
    try {
      const opened = await invoke<number>("pty_open", { cols: opening.cols, rows: opening.rows });
      if (term !== opening) {
        void invoke("pty_close", { id: opened });
        return;
      }
      id = opened;
    } catch (e) {
      if (term === opening) term.write(`\r\nCould not start a shell: ${errorText(e)}\r\n`);
      return;
    }
    term.onData((d) => id !== null && void invoke("pty_write", { id, data: d }));
    term.onResize(({ cols, rows }) => id !== null && void invoke("pty_resize", { id, cols, rows }));
    ro = new ResizeObserver(refit);
    ro.observe(el);
    if (visible) term.focus();
  }

  function stop(): void {
    if (id !== null) void invoke("pty_close", { id });
    id = null;
    ro?.disconnect();
    term?.dispose();
    term = null;
  }

  async function restart(): Promise<void> {
    stop();
    await start();
  }

  $effect(() => {
    if (visible) requestAnimationFrame(() => {
      refit();
      term?.focus();
    });
  });

  // xterm draws to a canvas: hand it the active design's colours when they change.
  $effect(() => {
    void design.id;
    if (term) term.options.theme = current().term;
  });

  onMount(() => {
    unlisten = listen<{ id: number; data?: string; closed?: boolean }>("pty://data", (e) => {
      if (e.payload.id !== id || !term) return;
      if (e.payload.data) term.write(decode(e.payload.data));
      if (e.payload.closed) {
        term.write("\r\n[process exited]\r\n");
        id = null;
        ended = true;
      }
    });
    void start();
  });

  onDestroy(() => {
    stop();
    void unlisten?.then((f) => f());
  });
</script>

<div class="wrap">
  <div class="term" bind:this={el}></div>
  {#if ended}<button class="restart" onclick={restart}>Restart shell</button>{/if}
</div>

<style>
  .wrap {
    position: relative;
    height: 100%;
    background: var(--term-bg, var(--bg));
  }
  .term {
    position: absolute;
    inset: 4px 0 0 8px;
  }
  .restart {
    position: absolute;
    right: 12px;
    bottom: 12px;
  }
</style>
