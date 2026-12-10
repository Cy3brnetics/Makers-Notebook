<!--
  Easter-egg avatar: a dim subway car stacked floor to ceiling with generic
  glossy consoles, cables everywhere, status lights blinking in a slow
  pattern. Modes: thinking = faster blinking, speaking = a wave of light
  along the stacks driven by the speech envelope, alert = ceiling flicker,
  stood down = nearly dark. Static under reduced motion; paused offscreen.
-->
<script lang="ts">
  import type { AvatarMode, AvatarSize } from "../../assistant/avatar";
  import { smoothLevel } from "../../assistant/avatar";
  import { buildScene, VB } from "./subwayscene";

  interface Props {
    mode?: AvatarMode;
    size?: AvatarSize;
    level?: () => number;
    reduced?: boolean;
    visible?: boolean;
    greet?: boolean;
  }
  let { mode = "idle", size = "large", level = () => 0, reduced = false, visible = true, greet = false }: Props = $props();

  const scene = buildScene();
  const farLayers = scene.consoles.filter((c) => c.depth <= 3);
  const nearLayers = scene.consoles.filter((c) => c.depth > 3);
  const uid = `sw${Math.random().toString(36).slice(2, 8)}`;

  // Speech wave: one CSS variable updated per frame, only while speaking.
  let lvl = $state(0);
  $effect(() => {
    if (mode !== "speaking" || reduced || !visible) {
      lvl = 0;
      return;
    }
    let raf = 0;
    let last = 0;
    let cur = 0;
    const tick = (now: number) => {
      const dt = last ? now - last : 16;
      last = now;
      cur = smoothLevel(cur, level(), dt);
      lvl = Math.round(cur * 100) / 100;
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });
</script>

<svg
  class="egg mode-{mode} {size}"
  class:still={reduced}
  class:paused={!visible}
  viewBox="0 0 {VB} {VB}"
  style:--lvl={lvl}
  aria-hidden="true"
  preserveAspectRatio="xMidYMid slice"
>
  <defs>
    <linearGradient id="{uid}-gloss" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#2a2a30" />
      <stop offset="0.18" stop-color="#121215" />
      <stop offset="1" stop-color="#050506" />
    </linearGradient>
    <radialGradient id="{uid}-pool" cx="0.5" cy="0.22" r="0.75">
      <stop offset="0" stop-color="var(--egg-light)" stop-opacity="0.07" />
      <stop offset="1" stop-color="var(--egg-light)" stop-opacity="0" />
    </radialGradient>
    <radialGradient id="{uid}-vig" cx="0.5" cy="0.48" r="0.72">
      <stop offset="0.55" stop-color="#000" stop-opacity="0" />
      <stop offset="1" stop-color="#000" stop-opacity="0.85" />
    </radialGradient>
    <symbol id="{uid}-c" viewBox="0 0 70 14" preserveAspectRatio="none">
      <path d="M0,14L0,4.2Q0,1.6 3,1.3Q35,-1.4 67,1.3Q70,1.6 70,4.2L70,14Z" fill="url(#{uid}-gloss)" />
      <path d="M3,1.6Q35,-0.8 67,1.6" fill="none" stroke="#4a4a52" stroke-width="0.6" opacity="0.8" />
      <path d="M46,2.2V14" stroke="#000" stroke-width="0.8" />
      <path d="M46.7,2.4V14" stroke="#26262c" stroke-width="0.35" />
      <path d="M6,9.6H30" stroke="#000" stroke-width="0.9" />
      <path d="M6,10.4H30" stroke="#2a2a30" stroke-width="0.3" />
      <path d="M0.4,4.2V13.6" stroke="#3a3a42" stroke-width="0.4" opacity="0.7" />
    </symbol>
  </defs>

  <!-- shell -->
  <rect width={VB} height={VB} fill="#060607" />
  <path d={scene.ceiling} fill="#0f0f12" />
  <path d={scene.floor} fill="#0c0c0e" />
  <path d={scene.left} fill="#0e0e11" />
  <path d={scene.right} fill="#0e0e11" />
  {#each scene.windows as d (d)}
    <path {d} fill="#0b1118" stroke="#1b2028" stroke-width="0.5" />
  {/each}
  <rect x={scene.far.x} y={scene.far.y} width={scene.far.w} height={scene.far.h} fill="#0a0a0c" stroke="#1d1d22" stroke-width="0.6" />
  <rect class="farwin" x={scene.far.x + scene.far.w * 0.36} y={scene.far.y + scene.far.h * 0.16} width={scene.far.w * 0.28} height={scene.far.h * 0.3} rx="1" />
  {#each scene.lights as l (l.i)}
    <path class="light" class:flick={l.i === 2} d={l.d} />
  {/each}
  <rect width={VB} height={VB} fill="url(#{uid}-pool)" />

  {#snippet stack(list: typeof scene.consoles)}
    {#each list as c, i (i)}
      <use href="#{uid}-c" x={c.x} y={c.y} width={+(70 * c.s).toFixed(1)} height={+(14 * c.s).toFixed(1)} />
      {#if c.led}
        <circle
          class="led h{c.led.hue}{c.led.lit ? ' lit' : ''}"
          cx={c.led.x}
          cy={c.led.y}
          r={c.led.r}
          style={c.led.lit ? `animation-delay:${c.led.delay}s;--col:${c.col}` : undefined}
        />
      {/if}
    {/each}
  {/snippet}

  {@render stack(farLayers)}
  {#each scene.cables as c, i (i)}
    <path d={c.d} fill="none" stroke={i % 3 ? "#26262c" : "#2e2a26"} stroke-width={c.w} stroke-linecap="round" />
    <path d={c.d} fill="none" stroke="#4a4a52" stroke-width={c.w * 0.3} stroke-linecap="round" opacity="0.45" transform="translate(0 {-c.w * 0.25})" />
  {/each}
  {#each scene.poles as p, i (i)}
    <line x1={p.x} y1={p.y1} x2={p.x} y2={p.y2} stroke="#3a3a40" stroke-width={p.w} />
    <line x1={p.x - p.w * 0.25} y1={p.y1} x2={p.x - p.w * 0.25} y2={p.y2} stroke="#6a6a72" stroke-width={p.w * 0.25} opacity="0.5" />
  {/each}
  {@render stack(nearLayers)}

  <rect class="wash" width={VB} height={VB} />
  <rect width={VB} height={VB} fill="url(#{uid}-vig)" />
  {#if greet && size !== "small"}
    <text class="greet" x={VB / 2} y={VB - 46} text-anchor="middle">Can you hear me?</text>
  {/if}
</svg>

<style>
  .egg {
    --egg-led-a: #8fd3ff;
    --egg-led-b: var(--assistant-glow, var(--amber, #ffb347));
    --egg-led-c: #8dffa8;
    --egg-light: #dfe8ff;
    --blink: 3.2s;
    display: block;
    width: 100%;
    height: 100%;
    border-radius: inherit;
  }
  .light {
    fill: var(--egg-light);
    opacity: 0.22;
    filter: drop-shadow(0 0 2px var(--egg-light));
  }
  .light.flick {
    animation: flick 7s steps(1) infinite;
  }
  .farwin {
    fill: #3a4a66;
    opacity: 0.35;
  }
  .egg :global(.h0) {
    fill: var(--egg-led-a);
  }
  .egg :global(.h1) {
    fill: var(--egg-led-b);
  }
  .egg :global(.h2) {
    fill: var(--egg-led-c);
  }
  .egg :global(.led) {
    opacity: 0.12;
  }
  .egg :global(.led.lit) {
    opacity: 0.25;
    animation: blink var(--blink) ease-in-out infinite;
  }
  .wash {
    fill: var(--assistant-alert, #ffb000);
    opacity: 0;
    pointer-events: none;
  }

  .mode-thinking {
    --blink: 0.9s;
  }
  .mode-listening {
    --blink: 1.6s;
  }
  .mode-speaking :global(.led.lit) {
    animation-name: wave;
    animation-duration: 1.4s;
    animation-delay: calc(var(--col) * -0.1s) !important;
    opacity: calc(0.3 + var(--lvl) * 1.6);
  }
  .mode-alert .light {
    animation: flick 0.35s steps(1) infinite;
  }
  .mode-alert .wash {
    animation: alertwash 1.4s ease-out 1;
  }
  .mode-alert :global(.led.lit) {
    --blink: 0.4s;
  }
  .mode-stood_down {
    --blink: 6s;
    filter: brightness(0.45) saturate(0.6);
  }

  .greet {
    font: 500 7px var(--mono, ui-monospace, monospace);
    letter-spacing: 0.14em;
    fill: var(--egg-led-b);
    opacity: 0;
    animation: greet 6.5s ease-in-out 0.6s 1 forwards;
  }

  .paused :global(*),
  .paused {
    animation-play-state: paused !important;
  }
  .still :global(*),
  .still {
    animation: none !important;
  }
  .still .greet {
    opacity: 0.8;
  }
  @media (prefers-reduced-motion: reduce) {
    .egg :global(*),
    .egg {
      animation: none !important;
    }
    .greet {
      opacity: 0.8;
    }
  }

  @keyframes blink {
    0%,
    100% {
      opacity: 0.18;
    }
    45% {
      opacity: 0.95;
    }
    55% {
      opacity: 0.8;
    }
  }
  @keyframes wave {
    0%,
    100% {
      filter: brightness(0.8);
    }
    50% {
      filter: brightness(1.8);
    }
  }
  @keyframes flick {
    0% {
      opacity: 0.22;
    }
    3% {
      opacity: 0.05;
    }
    5% {
      opacity: 0.24;
    }
    7% {
      opacity: 0.08;
    }
    9%,
    100% {
      opacity: 0.22;
    }
  }
  @keyframes alertwash {
    0% {
      opacity: 0.22;
    }
    100% {
      opacity: 0;
    }
  }
  @keyframes greet {
    0% {
      opacity: 0;
    }
    18%,
    70% {
      opacity: 0.85;
    }
    100% {
      opacity: 0;
    }
  }
</style>
