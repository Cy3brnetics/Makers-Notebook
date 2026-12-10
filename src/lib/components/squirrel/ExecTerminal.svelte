<script lang="ts">
  // Interactive shell inside a container (engine exec with a TTY), drawn
  // with the app's xterm terminal. Opened only after a confirmation.
  import { onDestroy, onMount } from "svelte";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";
  import { sq, onSq, SQ_EVENTS } from "../../squirrel/api";
  import { current, design } from "../../design.svelte";
  import { errorText } from "../../state.svelte";

  let { host, id, shell, token, onclose }: { host: string; id: string; shell: string; token: string; onclose: () => void } = $props();

  let el: HTMLDivElement | undefined = $state();
  let term: Terminal | null = null;
  let fit: FitAddon | null = null;
  let session: number | null = null;
  let ro: ResizeObserver | null = null;
  let un: (() => void) | null = null;
  let ended = $state(false);

  function decode(b64: string): Uint8Array {
    const s = atob(b64);
    const out = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
    return out;
  }

  function refit(): void {
    if (el && el.offsetWidth > 0 && el.offsetHeight > 0) fit?.fit();
  }

  onMount(async () => {
    if (!el) return;
    term = new Terminal({ fontFamily: '"JetBrains Mono", "Fira Code", monospace', fontSize: 12, theme: current().term, cursorBlink: true, scrollback: 3000 });
    fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    refit();
    un = await onSq<{ session: number; data?: string; closed?: boolean }>(SQ_EVENTS.exec, (p) => {
      if (p.session !== session || !term) return;
      if (p.data) term.write(decode(p.data));
      if (p.closed) {
        term.write("\r\n[shell exited]\r\n");
        session = null;
        ended = true;
      }
    });
    try {
      session = (await sq.execOpen(host, id, shell, term.cols, term.rows, token)).session;
    } catch (e) {
      term.write(`\r\nCould not open a shell: ${errorText(e)}\r\n`);
      ended = true;
      return;
    }
    term.onData((d) => session !== null && void sq.execWrite(session, d));
    term.onResize(({ cols, rows }) => session !== null && void sq.execResize(session, cols, rows));
    ro = new ResizeObserver(refit);
    ro.observe(el);
    term.focus();
  });

  $effect(() => {
    void design.id;
    if (term) term.options.theme = current().term;
  });

  onDestroy(() => {
    if (session !== null) void sq.execClose(session);
    ro?.disconnect();
    un?.();
    term?.dispose();
  });
</script>

<div class="exec">
  <div class="sq-toolbar">
    <span class="mono small">{shell} in {id}</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={onclose}>{ended ? "Close" : "End shell"}</button>
  </div>
  <div class="term" bind:this={el}></div>
</div>

<style>
  .exec {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 260px;
  }
  .term {
    flex: 1;
    min-height: 240px;
    background: var(--term-bg, var(--bg));
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px;
  }
  .small {
    font-size: 11px;
  }
</style>
