<script lang="ts">
  // One CAD column, two views: Assembly (place and move parts) and Part (the
  // full OpenSCAD render with customizer and STL/3MF export).
  let { current, onassembly, onpart, assemblyTitle = "Assembly: drag parts in and arrange them", partTitle = "Part: the full OpenSCAD render, customizer and export" }: { current: "assembly" | "part"; onassembly?: () => void; onpart?: () => void; assemblyTitle?: string; partTitle?: string } = $props();
</script>

<span class="seg" role="group" aria-label="CAD view">
  <button class:on={current === "assembly"} aria-pressed={current === "assembly"} disabled={current !== "assembly" && !onassembly} onclick={() => current !== "assembly" && onassembly?.()} title={assemblyTitle}>Assembly</button>
  <button class:on={current === "part"} aria-pressed={current === "part"} disabled={current !== "part" && !onpart} onclick={() => current !== "part" && onpart?.()} title={partTitle}>Render</button>
</span>

<style>
  .seg {
    display: inline-flex;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .seg button {
    min-height: 0;
    padding: 2px 10px;
    font-size: 11px;
    border: none;
    border-radius: 0;
    background: transparent;
    color: var(--fg-dim);
  }
  .seg button + button {
    border-left: 1px solid var(--border-strong);
  }
  .seg button.on {
    background: var(--accent);
    color: var(--on-accent, #000);
  }
</style>
