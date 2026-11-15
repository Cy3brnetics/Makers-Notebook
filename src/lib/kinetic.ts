// Momentum panning for the column strip: drag with the middle mouse button
// (or on empty strip background) and the strip keeps gliding, slowing with
// friction. Pure maths here; the DOM glue lives in ColumnStrip.svelte.

export interface Sample { x: number; t: number }

/** Release velocity in px/ms from the last ~80 ms of pointer samples. */
export function releaseVelocity(samples: Sample[], now: number): number {
  const recent = samples.filter((s) => now - s.t <= 80);
  if (recent.length < 2) return 0;
  const a = recent[0];
  const b = recent[recent.length - 1];
  const dt = b.t - a.t;
  return dt > 0 ? (b.x - a.x) / dt : 0;
}

/** One animation step: new velocity after `dt` ms of exponential friction. */
export function decay(v: number, dt: number, friction = 0.004): number {
  const nv = v * Math.exp(-friction * dt);
  return Math.abs(nv) < 0.02 ? 0 : nv;
}

/** Total glide distance for a release velocity (closed form of `decay`). */
export function glideDistance(v: number, friction = 0.004): number {
  return v / friction;
}
