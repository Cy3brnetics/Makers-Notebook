<!--
  The assistant's face. Orb by default (canvas 2D), the unlocked easter egg
  (SubwayAvatar) when chosen. Draws only while visible, at a low frame rate,
  and not at all beyond one static frame under prefers-reduced-motion.

  Mount anywhere:  <AssistantAvatar size="small" />  (status bar chip, 20px)
                   <AssistantAvatar size="medium" />  (chat header, 64px)
                   <AssistantAvatar size="large" />   (assistant panel, 240px)
  Mode, level and caption follow `assistantVoice` unless passed in.
-->
<script lang="ts">
  import { onMount } from "svelte";
  import {
    AVATAR_PX,
    SequenceDetector,
    easeWeights,
    modeCaption,
    motionPolicy,
    parseColor,
    settledWeights,
    smoothLevel,
    type AvatarKind,
    type AvatarMode,
    type AvatarSize,
  } from "../../assistant/avatar";
  import { assistantSettings } from "../../assistant/settings.svelte";
  import { assistantVoice } from "../../assistant/voice.svelte";
  import { drawOrb, type RGB } from "./orbdraw";
  import SubwayAvatar from "./SubwayAvatar.svelte";

  interface Props {
    size?: AvatarSize;
    mode?: AvatarMode;
    kind?: AvatarKind;
    hud?: boolean;
    task?: string | null;
    /** Speech level 0..1 at a moment (defaults to the shared voice). */
    level?: () => number;
    /** Mic level 0..1 (defaults to the shared voice). */
    mic?: () => number;
    /** Force reduced motion (tests, screenshots); otherwise from the OS. */
    reducedMotion?: boolean;
    /** Show the egg's one-time caption. */
    greet?: boolean;
  }
  let {
    size = "medium",
    mode = undefined,
    kind = undefined,
    hud = undefined,
    task = undefined,
    level = () => assistantVoice.level(),
    mic = () => assistantVoice.micLevel,
    reducedMotion = undefined,
    greet = false,
  }: Props = $props();

  const prefs = $derived(assistantSettings.prefs);
  const m: AvatarMode = $derived(mode ?? assistantVoice.mode);
  const k: AvatarKind = $derived(kind ?? prefs.avatar);
  const showHud = $derived((hud ?? prefs.hud) && size !== "small");
  const caption = $derived(modeCaption(m, size === "large" ? (task === undefined ? assistantVoice.task : task) : null));
  const px = $derived(AVATAR_PX[size]);

  let wrap: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let probe: HTMLSpanElement | undefined = $state();
  let osReduced = $state(false);
  let visible = $state(true);
  const reduced = $derived(reducedMotion ?? osReduced);

  let colors: { glow: RGB; core: RGB; alert: RGB } = { glow: [255, 179, 71], core: [255, 248, 236], alert: [255, 176, 0] };
  function readColors() {
    if (!probe) return;
    const c = (v: string, fb: RGB) => {
      probe!.style.color = v;
      return parseColor(getComputedStyle(probe!).color, fb);
    };
    colors = {
      glow: c("var(--assistant-glow, var(--amber, #ffb347))", colors.glow),
      core: c("var(--assistant-core, #fff8ec)", colors.core),
      alert: c("var(--assistant-alert, var(--amber, #ffb000))", colors.alert),
    };
  }

  onMount(() => {
    readColors();
    const mq = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)");
    osReduced = !!mq?.matches;
    const onMq = () => (osReduced = !!mq?.matches);
    mq?.addEventListener?.("change", onMq);
    let inView = true;
    const update = () => (visible = inView && document.visibilityState !== "hidden");
    const io = typeof IntersectionObserver !== "undefined" ? new IntersectionObserver((es) => ((inView = es.some((e) => e.isIntersecting)), update())) : null;
    if (wrap) io?.observe(wrap);
    document.addEventListener("visibilitychange", update);
    // Re-read colours when the design changes.
    const mo = new MutationObserver(() => readColors());
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-design", "class", "style"] });
    return () => {
      mq?.removeEventListener?.("change", onMq);
      io?.disconnect();
      document.removeEventListener("visibilitychange", update);
      mo.disconnect();
    };
  });

  // Draw loop: setTimeout-paced so idle costs ~20 wakeups/s, none when hidden.
  let weights = settledWeights("idle");
  let lvl = 0;
  let micLvl = 0;
  let last = 0;
  $effect(() => {
    if (k !== "orb" || !canvas) return;
    const policy = motionPolicy(m, size, reduced, visible);
    const mode = m;
    const cv = canvas;
    const dpr = Math.min(2, globalThis.devicePixelRatio || 1);
    const side = Math.round(px * dpr);
    if (cv.width !== side) cv.width = cv.height = side;
    const ctx = cv.getContext("2d");
    if (!ctx) return;
    const frame = (now: number) => {
      const dt = last ? Math.min(200, now - last) : 16;
      last = now;
      weights = easeWeights(weights, mode, dt);
      lvl = smoothLevel(lvl, level(), dt);
      micLvl = smoothLevel(micLvl, mic(), dt, 30, 220);
      drawOrb(ctx, side, side, dpr, { t: now, w: weights, level: lvl, mic: micLvl, size, ...colors });
    };
    if (!policy.animate) {
      weights = settledWeights(mode);
      drawOrb(ctx, side, side, dpr, { t: 1150, w: weights, level: mode === "speaking" ? 0.15 : 0, mic: mode === "listening" ? 0.3 : 0, size, ...colors });
      return;
    }
    let timer: ReturnType<typeof setTimeout> | undefined;
    let raf = 0;
    let alive = true;
    const loop = () => {
      raf = requestAnimationFrame((now) => {
        if (!alive) return;
        frame(now);
        timer = setTimeout(loop, Math.max(0, policy.frameMs - 4));
      });
    };
    loop();
    return () => {
      alive = false;
      clearTimeout(timer);
      cancelAnimationFrame(raf);
      last = 0;
    };
  });

  // Konami-style unlock while the avatar has keyboard focus.
  const seq = new SequenceDetector();
  function onkey(e: KeyboardEvent) {
    if (seq.feed(e.key)) assistantSettings.unlock();
  }
</script>

<!-- Focusable so the unlock sequence can be typed on it; it stays an image to assistive tech. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class="avatar {size} {k} mode-{m}"
  class:hud={showHud}
  class:reduced
  bind:this={wrap}
  style:--px="{px}px"
  role="img"
  aria-label="{prefs.name}: {caption}"
  tabindex={size === "small" ? -1 : 0}
  onkeydown={onkey}
>
  {#if k === "subway"}
    <SubwayAvatar mode={m} {size} {level} {reduced} {visible} {greet} />
  {:else}
    <canvas bind:this={canvas} style:width="{px}px" style:height="{px}px"></canvas>
  {/if}
  {#if showHud}
    <i class="br tl"></i><i class="br tr"></i><i class="br bl"></i><i class="br brr"></i>
    <div class="scan" aria-hidden="true"></div>
    {#if size === "large"}
      <span class="cap top" aria-hidden="true">{prefs.name.toUpperCase().slice(0, 18)}</span>
      <span class="cap code" aria-hidden="true">{prefs.muted ? "VOX·OFF" : "VOX·ON"}</span>
    {/if}
    <span class="cap bottom" aria-hidden="true"><b class="dot"></b>{caption}</span>
  {/if}
  <span class="probe" bind:this={probe} aria-hidden="true"></span>
</div>

<style>
  .avatar {
    --hud: var(--assistant-hud, color-mix(in srgb, var(--amber, #ffb347) 70%, white));
    position: relative;
    display: inline-grid;
    place-items: center;
    width: var(--px);
    height: var(--px);
    flex: none;
    border-radius: 50%;
    background: radial-gradient(circle at 50% 50%, var(--assistant-bg, #0b0b0d) 0%, color-mix(in srgb, var(--assistant-bg, #0b0b0d) 70%, transparent) 70%, transparent 100%);
    outline: none;
    isolation: isolate;
  }
  .avatar.hud,
  .avatar.subway {
    border-radius: 4px;
    background: var(--assistant-bg, #0b0b0d);
  }
  .avatar.small {
    vertical-align: middle;
  }
  .avatar:focus-visible {
    box-shadow: 0 0 0 1px var(--hud);
  }
  canvas {
    display: block;
  }
  .probe {
    position: absolute;
    width: 0;
    height: 0;
    overflow: hidden;
    pointer-events: none;
  }

  /* HUD: thin corner brackets, faint scanlines, monospace captions. */
  .br {
    position: absolute;
    width: 14%;
    height: 14%;
    max-width: 22px;
    max-height: 22px;
    border: 0 solid var(--hud);
    opacity: 0.8;
    pointer-events: none;
  }
  .tl {
    top: 4px;
    left: 4px;
    border-top-width: 1px;
    border-left-width: 1px;
  }
  .tr {
    top: 4px;
    right: 4px;
    border-top-width: 1px;
    border-right-width: 1px;
  }
  .bl {
    bottom: 4px;
    left: 4px;
    border-bottom-width: 1px;
    border-left-width: 1px;
  }
  .brr {
    bottom: 4px;
    right: 4px;
    border-bottom-width: 1px;
    border-right-width: 1px;
  }
  .mode-alert .br {
    border-color: var(--assistant-alert, var(--amber, #ffb000));
    opacity: 1;
  }
  .scan {
    position: absolute;
    inset: 0;
    pointer-events: none;
    border-radius: inherit;
    background: repeating-linear-gradient(to bottom, rgba(255, 255, 255, 0.045) 0 1px, transparent 1px 3px);
    mix-blend-mode: screen;
  }
  .cap {
    position: absolute;
    font: 500 9px/1 var(--mono, ui-monospace, monospace);
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--hud);
    opacity: 0.85;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    pointer-events: none;
  }
  .medium .cap.bottom {
    font-size: 6px;
    letter-spacing: 0.08em;
    bottom: 2px;
    left: 4px;
    right: 4px;
    text-align: center;
  }
  .medium .cap.bottom .dot {
    display: none;
  }
  .cap.bottom {
    bottom: 9px;
    left: 12px;
    right: 12px;
  }
  .cap.top {
    top: 9px;
    left: 12px;
    max-width: 55%;
  }
  .cap.code {
    top: 9px;
    right: 12px;
    opacity: 0.55;
  }
  .dot {
    display: inline-block;
    width: 5px;
    height: 5px;
    margin-right: 6px;
    border-radius: 50%;
    background: var(--hud);
    vertical-align: 1px;
  }
  .mode-listening .dot,
  .mode-speaking .dot {
    animation: blink 1.1s steps(2) infinite;
  }
  .mode-stood_down .cap,
  .mode-stood_down .br {
    opacity: 0.4;
  }
  @keyframes blink {
    50% {
      opacity: 0.2;
    }
  }
  .reduced .dot {
    animation: none;
  }
  @media (prefers-reduced-motion: reduce) {
    .dot {
      animation: none !important;
    }
  }
</style>
