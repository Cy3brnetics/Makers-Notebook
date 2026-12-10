// Canvas 2D renderer for the glowing orb. Kept out of the component so the
// component only handles lifecycle (visibility, reduced motion, colours).

import { envelopeScale, type AvatarSize, type Weights } from "../../assistant/avatar";

export type RGB = [number, number, number];

export interface OrbFrame {
  t: number; // ms
  w: Weights;
  level: number; // speech RMS, smoothed
  mic: number; // mic RMS, smoothed
  size: AvatarSize;
  glow: RGB;
  core: RGB;
  alert: RGB;
}

const rgba = (c: RGB, a: number) => `rgba(${c[0]},${c[1]},${c[2]},${Math.max(0, Math.min(1, a)).toFixed(3)})`;
const mix = (a: RGB, b: RGB, k: number): RGB => [0, 1, 2].map((i) => Math.round(a[i] + (b[i] - a[i]) * k)) as RGB;
const TAU = Math.PI * 2;

export function drawOrb(ctx: CanvasRenderingContext2D, W: number, H: number, dpr: number, f: OrbFrame): void {
  const { t, w } = f;
  ctx.clearRect(0, 0, W, H);
  const cx = W / 2;
  const cy = H / 2;
  const R = Math.min(W, H) / 2;
  const small = f.size === "small";
  const r = R * (small ? 0.5 : 0.34);

  const breathe = 0.5 + 0.5 * Math.sin((t / 4600) * TAU);
  const flare = w.alert;
  const scale =
    1 +
    w.idle * 0.04 * (breathe - 0.5) * 2 +
    w.speaking * (envelopeScale(f.level) - 1) +
    w.listening * (0.03 + 0.1 * f.mic) +
    w.thinking * 0.025 * Math.sin((t / 650) * TAU) +
    flare * 0.14 +
    w.stood_down * -0.06;
  const dim = 1 - 0.62 * w.stood_down;
  const intensity = (0.78 + 0.22 * breathe * w.idle + 0.5 * f.level * w.speaking + 0.2 * flare) * dim;
  const glow = mix(f.glow, f.alert, Math.min(1, flare * 1.2));
  const rr = r * scale;

  ctx.save();
  ctx.globalCompositeOperation = "lighter";

  // Halo.
  const halo = ctx.createRadialGradient(cx, cy, rr * 0.25, cx, cy, rr * (small ? 2 : 2.7 + flare * 0.9));
  halo.addColorStop(0, rgba(glow, 0.5 * intensity));
  halo.addColorStop(0.42, rgba(glow, 0.16 * intensity));
  halo.addColorStop(1, rgba(glow, 0));
  ctx.fillStyle = halo;
  ctx.fillRect(0, 0, W, H);

  // Core: white-hot centre fading to the accent.
  const core = ctx.createRadialGradient(cx - rr * 0.18, cy - rr * 0.2, 0, cx, cy, rr);
  core.addColorStop(0, rgba(f.core, 0.95 * intensity));
  core.addColorStop(0.38, rgba(mix(f.core, glow, 0.45), 0.85 * intensity));
  core.addColorStop(0.82, rgba(glow, 0.5 * intensity));
  core.addColorStop(1, rgba(glow, 0));
  ctx.fillStyle = core;
  ctx.beginPath();
  ctx.arc(cx, cy, rr, 0, TAU);
  ctx.fill();

  if (small) {
    if (w.thinking > 0.05) arc(ctx, cx, cy, r * 1.55, (t / 500) % TAU, 1.6, rgba(glow, 0.8 * w.thinking), 1.2 * dpr);
    ctx.restore();
    return;
  }

  // Fine outer ring (reads as a lens edge).
  ctx.lineWidth = 1 * dpr;
  ctx.strokeStyle = rgba(glow, (0.22 + 0.1 * breathe) * dim);
  if (w.stood_down > 0.05) ctx.setLineDash([3 * dpr, 4 * dpr]);
  ctx.beginPath();
  ctx.arc(cx, cy, rr * 1.22, 0, TAU);
  ctx.stroke();
  ctx.setLineDash([]);

  // Listening: ripples, stronger and wider with mic level.
  if (w.listening > 0.02) {
    for (let i = 0; i < 3; i++) {
      const ph = (t / 1700 + i / 3) % 1;
      const rad = rr * (1.15 + ph * (0.9 + 1.1 * f.mic));
      ctx.lineWidth = (1 + 1.5 * f.mic) * dpr;
      ctx.strokeStyle = rgba(glow, (1 - ph) * (0.35 + 0.6 * f.mic) * w.listening);
      ctx.beginPath();
      ctx.arc(cx, cy, rad, 0, TAU);
      ctx.stroke();
    }
  }

  // Thinking: counter-rotating segment arcs and orbiting particles.
  if (w.thinking > 0.02) {
    for (let i = 0; i < 3; i++) {
      const dir = i % 2 ? -1 : 1;
      const start = dir * (t / (1100 + i * 420)) * TAU * 0.25 + i * 2;
      const len = 0.7 + 0.45 * Math.sin(t / 800 + i * 1.7);
      arc(ctx, cx, cy, rr * (1.42 + i * 0.17), start, len, rgba(glow, (0.65 - i * 0.15) * w.thinking), (1.6 - i * 0.3) * dpr);
    }
    ctx.fillStyle = rgba(f.core, 0.75 * w.thinking);
    for (let k = 0; k < 8; k++) {
      const a = (t / 1500) * TAU * (k % 2 ? 0.7 : 1) + (k * TAU) / 8;
      const orbit = rr * (1.95 + 0.12 * Math.sin(t / 400 + k));
      ctx.beginPath();
      ctx.arc(cx + Math.cos(a) * orbit, cy + Math.sin(a) * orbit * 0.92, (1 + (k % 3) * 0.4) * dpr, 0, TAU);
      ctx.fill();
    }
  }

  // Speaking: an inner ring that tracks the envelope.
  if (w.speaking > 0.02) {
    ctx.lineWidth = (1 + 2 * f.level) * dpr;
    ctx.strokeStyle = rgba(f.core, Math.min(0.9, 0.15 + f.level * 2.2) * w.speaking);
    ctx.beginPath();
    ctx.arc(cx, cy, rr * (0.56 + f.level * 0.5), 0, TAU);
    ctx.stroke();
    ctx.strokeStyle = rgba(glow, Math.min(0.7, f.level * 1.8) * w.speaking);
    ctx.beginPath();
    ctx.arc(cx, cy, rr * (1.3 + f.level * 0.7), 0, TAU);
    ctx.stroke();
  }

  // Alert: a short flare with four tick marks.
  if (flare > 0.02) {
    ctx.strokeStyle = rgba(f.alert, 0.8 * flare);
    ctx.lineWidth = 1.5 * dpr;
    for (let k = 0; k < 4; k++) {
      const a = (k * TAU) / 4 + Math.PI / 4;
      const r1 = rr * 1.5;
      const r2 = rr * (1.75 + 0.25 * flare);
      ctx.beginPath();
      ctx.moveTo(cx + Math.cos(a) * r1, cy + Math.sin(a) * r1);
      ctx.lineTo(cx + Math.cos(a) * r2, cy + Math.sin(a) * r2);
      ctx.stroke();
    }
  }
  ctx.restore();
}

function arc(ctx: CanvasRenderingContext2D, cx: number, cy: number, r: number, start: number, len: number, style: string, lw: number) {
  ctx.lineWidth = lw;
  ctx.lineCap = "round";
  ctx.strokeStyle = style;
  ctx.beginPath();
  ctx.arc(cx, cy, r, start, start + len);
  ctx.stroke();
}
