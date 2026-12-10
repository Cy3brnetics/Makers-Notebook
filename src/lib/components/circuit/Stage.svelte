<script lang="ts">
  import type { Snippet } from "svelte";
  import { fitBounds, screenToWorld, zoomAt, type ViewBox } from "../../circuit/logic";
  import type { P } from "../../circuit/types";

  // Pan/zoom SVG stage shared by the three views. Wheel zooms at the
  // pointer, dragging empty space (or with the middle button) pans, and
  // pointer events reach the view in world coordinates.
  let {
    bounds,
    label,
    children,
    onDown,
    onMove,
    onUp,
    onKey,
    background = "var(--panel)",
  }: {
    bounds: [number, number, number, number];
    label: string;
    children: Snippet;
    /** Return true when the view handled the press (no panning). */
    onDown?: (w: P, e: PointerEvent) => boolean;
    onMove?: (w: P, e: PointerEvent) => void;
    onUp?: (w: P, e: PointerEvent) => void;
    onKey?: (e: KeyboardEvent) => void;
    background?: string;
  } = $props();

  let host: SVGSVGElement | undefined = $state();
  // svelte-ignore state_referenced_locally
  let view = $state<ViewBox>(fitBounds(bounds));
  let pan: { x: number; y: number; v: ViewBox } | null = null;
  let fittedTo = "";

  $effect(() => {
    const key = bounds.join(",");
    if (!fittedTo) {
      fittedTo = key;
      view = fitBounds(bounds);
    }
  });

  export function fit(): void {
    view = fitBounds(bounds);
  }

  function world(e: { clientX: number; clientY: number }): P {
    const r = host!.getBoundingClientRect();
    return screenToWorld(view, r, e.clientX, e.clientY);
  }

  function wheel(e: WheelEvent): void {
    e.preventDefault();
    view = zoomAt(view, world(e), Math.exp(e.deltaY * 0.0015));
  }

  function down(e: PointerEvent): void {
    host?.focus();
    const w = world(e);
    if (e.button === 0 && onDown?.(w, e)) {
      host?.setPointerCapture(e.pointerId);
      return;
    }
    pan = { x: e.clientX, y: e.clientY, v: { ...view } };
    host?.setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent): void {
    if (pan && host) {
      const r = host.getBoundingClientRect();
      const s = Math.min(r.width / view.w, r.height / view.h);
      view = { ...pan.v, x: pan.v.x - (e.clientX - pan.x) / s, y: pan.v.y - (e.clientY - pan.y) / s };
      return;
    }
    onMove?.(world(e), e);
  }

  function up(e: PointerEvent): void {
    if (pan) {
      pan = null;
      return;
    }
    onUp?.(world(e), e);
  }

  function key(e: KeyboardEvent): void {
    const step = view.w / 10;
    if (e.key === "+" || e.key === "=") view = zoomAt(view, [view.x + view.w / 2, view.y + view.h / 2], 0.8);
    else if (e.key === "-") view = zoomAt(view, [view.x + view.w / 2, view.y + view.h / 2], 1.25);
    else if (e.key === "0") fit();
    else if (e.key === "ArrowLeft" && e.shiftKey) view = { ...view, x: view.x - step };
    else if (e.key === "ArrowRight" && e.shiftKey) view = { ...view, x: view.x + step };
    else if (e.key === "ArrowUp" && e.shiftKey) view = { ...view, y: view.y - step };
    else if (e.key === "ArrowDown" && e.shiftKey) view = { ...view, y: view.y + step };
    else {
      onKey?.(e);
      return;
    }
    e.preventDefault();
  }
</script>

<!-- A keyboard-operable canvas: +/- zoom, 0 fit, Shift+arrows pan, view keys (R, Delete, Esc). -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<svg
  bind:this={host}
  class="stage"
  role="application"
  aria-label={label}
  tabindex="0"
  viewBox="{view.x} {view.y} {view.w} {view.h}"
  preserveAspectRatio="xMidYMid meet"
  style="background:{background}"
  onwheel={wheel}
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onkeydown={key}
>
  {@render children()}
</svg>

<style>
  .stage {
    width: 100%;
    height: 100%;
    min-height: 240px;
    display: block;
    outline: none;
    touch-action: none;
    border-radius: var(--radius);
  }
  .stage:focus-visible {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
</style>
