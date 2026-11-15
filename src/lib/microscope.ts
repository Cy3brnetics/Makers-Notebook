// Microscope image tools: focus stacking, translation alignment, golden-
// sample difference, and pixel ↔ millimetre calibration. Images are RGBA
// (like ImageData), processed on the CPU; frames are a few megapixels.

export interface Img {
  width: number;
  height: number;
  data: Uint8ClampedArray;
}

export function gray(im: Img): Float32Array {
  const g = new Float32Array(im.width * im.height);
  for (let i = 0; i < g.length; i++) g[i] = 0.299 * im.data[i * 4] + 0.587 * im.data[i * 4 + 1] + 0.114 * im.data[i * 4 + 2];
  return g;
}

/** Box blur of radius r (separable, edge-clamped). */
function blur(a: Float32Array, w: number, h: number, r: number): Float32Array {
  const tmp = new Float32Array(a.length), out = new Float32Array(a.length);
  const n = 2 * r + 1;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      let s = 0;
      for (let k = -r; k <= r; k++) s += a[y * w + Math.min(w - 1, Math.max(0, x + k))];
      tmp[y * w + x] = s / n;
    }
  }
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      let s = 0;
      for (let k = -r; k <= r; k++) s += tmp[Math.min(h - 1, Math.max(0, y + k)) * w + x];
      out[y * w + x] = s / n;
    }
  }
  return out;
}

/** Local sharpness: |Laplacian| smoothed, high where the image is in focus. */
export function sharpness(im: Img, r = 2): Float32Array {
  const { width: w, height: h } = im;
  const g = gray(im);
  const lap = new Float32Array(g.length);
  for (let y = 1; y < h - 1; y++) {
    for (let x = 1; x < w - 1; x++) {
      const i = y * w + x;
      lap[i] = Math.abs(4 * g[i] - g[i - 1] - g[i + 1] - g[i - w] - g[i + w]);
    }
  }
  return blur(lap, w, h, r);
}

/** Merge frames focused at different depths: each pixel from the sharpest frame there. */
export function focusStack(frames: Img[]): Img {
  if (!frames.length) throw new Error("no frames");
  const { width: w, height: h } = frames[0];
  if (frames.some((f) => f.width !== w || f.height !== h)) throw new Error("frames differ in size");
  // Local sharpness, plus a wide-context term that breaks ties inside flat
  // areas (a pad interior belongs to whichever frame has its edges in focus).
  const sharp = frames.map((f) => {
    const near = sharpness(f, 2), wide = sharpness(f, 8);
    return near.map((v, i) => v + 0.5 * wide[i]);
  });
  const out = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    let best = 0;
    for (let k = 1; k < frames.length; k++) if (sharp[k][i] > sharp[best][i]) best = k;
    out.set(frames[best].data.subarray(i * 4, i * 4 + 4), i * 4);
  }
  return { width: w, height: h, data: out };
}

function downscale(g: Float32Array, w: number, h: number, f: number): { g: Float32Array; w: number; h: number } {
  const W = Math.max(1, Math.floor(w / f)), H = Math.max(1, Math.floor(h / f));
  const o = new Float32Array(W * H);
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      let s = 0;
      for (let j = 0; j < f; j++) for (let i = 0; i < f; i++) s += g[(y * f + j) * w + x * f + i];
      o[y * W + x] = s / (f * f);
    }
  }
  return { g: o, w: W, h: H };
}

function sad(a: Float32Array, b: Float32Array, w: number, h: number, dx: number, dy: number): number {
  let s = 0, n = 0;
  const m = Math.max(Math.abs(dx), Math.abs(dy));
  for (let y = m; y < h - m; y += 1) {
    for (let x = m; x < w - m; x += 1) {
      s += Math.abs(a[y * w + x] - b[(y + dy) * w + x + dx]);
      n++;
    }
  }
  return n ? s / n : Infinity;
}

/** Shift (dx, dy) such that b(x+dx, y+dy) ≈ a(x, y), searched up to `max` pixels (coarse to fine). */
export function align(a: Img, b: Img, max = 32): { dx: number; dy: number } {
  if (a.width !== b.width || a.height !== b.height) throw new Error("images differ in size");
  const { width: w, height: h } = a;
  const ga = gray(a), gb = gray(b);
  const f = Math.max(1, Math.min(8, Math.floor(Math.min(w, h) / 64)));
  const A = downscale(ga, w, h, f), B = downscale(gb, w, h, f);
  const r = Math.ceil(max / f);
  let best = { dx: 0, dy: 0, e: Infinity };
  for (let dy = -r; dy <= r; dy++) for (let dx = -r; dx <= r; dx++) {
    const e = sad(A.g, B.g, A.w, A.h, dx, dy);
    if (e < best.e) best = { dx, dy, e };
  }
  let fine = { dx: best.dx * f, dy: best.dy * f, e: Infinity };
  const cx = fine.dx, cy = fine.dy;
  for (let dy = cy - f; dy <= cy + f; dy++) for (let dx = cx - f; dx <= cx + f; dx++) {
    const e = sad(ga, gb, w, h, dx, dy);
    if (e < fine.e) fine = { dx, dy, e };
  }
  return { dx: fine.dx, dy: fine.dy };
}

export interface Diff {
  /** Red where the test image differs from the golden one, over a dimmed golden image. */
  overlay: Img;
  changed: number;
  /** Boxes (in pixels) around clusters of change on a 16-px grid. */
  regions: { x: number; y: number; w: number; h: number }[];
}

/** Compare `test` against `golden` after shifting test by (dx, dy). */
export function diff(golden: Img, test: Img, dx: number, dy: number, threshold = 40): Diff {
  const { width: w, height: h } = golden;
  const ga = blur(gray(golden), w, h, 1), gb = blur(gray(test), w, h, 1);
  const out = new Uint8ClampedArray(w * h * 4);
  const cell = 16, cw = Math.ceil(w / cell), ch = Math.ceil(h / cell);
  const cells = new Uint32Array(cw * ch);
  let changed = 0;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const i = y * w + x;
      const xs = x + dx, ys = y + dy;
      // Skip a 2-px margin at both images' edges, where blurring clamps differently.
      const inside = xs >= 2 && ys >= 2 && xs < w - 2 && ys < h - 2 && x >= 2 && y >= 2 && x < w - 2 && y < h - 2;
      const d = inside ? Math.abs(ga[i] - gb[ys * w + xs]) : 0;
      const v = ga[i] * 0.5;
      if (d > threshold) {
        changed++;
        cells[Math.floor(y / cell) * cw + Math.floor(x / cell)]++;
        out.set([255, 40, 40, 255], i * 4);
      } else out.set([v, v, v, 255], i * 4);
    }
  }
  // Merge neighbouring busy cells into boxes (flood fill on the grid).
  const busy = (k: number) => cells[k] > (cell * cell) / 20;
  const seen = new Uint8Array(cw * ch);
  const regions: Diff["regions"] = [];
  for (let k = 0; k < cw * ch; k++) {
    if (!busy(k) || seen[k]) continue;
    let [x0, y0, x1, y1] = [k % cw, Math.floor(k / cw), k % cw, Math.floor(k / cw)];
    const stack = [k];
    seen[k] = 1;
    while (stack.length) {
      const c = stack.pop()!;
      const cx = c % cw, cy = Math.floor(c / cw);
      x0 = Math.min(x0, cx); x1 = Math.max(x1, cx); y0 = Math.min(y0, cy); y1 = Math.max(y1, cy);
      for (const [nx, ny] of [[cx + 1, cy], [cx - 1, cy], [cx, cy + 1], [cx, cy - 1]]) {
        if (nx < 0 || ny < 0 || nx >= cw || ny >= ch) continue;
        const n = ny * cw + nx;
        if (busy(n) && !seen[n]) {
          seen[n] = 1;
          stack.push(n);
        }
      }
    }
    regions.push({ x: x0 * cell, y: y0 * cell, w: (x1 - x0 + 1) * cell, h: (y1 - y0 + 1) * cell });
  }
  return { overlay: { width: w, height: h, data: out }, changed, regions };
}

/** Pixels per millimetre from a line of `px` pixels over a known `mm` distance. */
export function calibrate(px: number, mm: number): number | null {
  return px > 0 && mm > 0 ? px / mm : null;
}

/** "1.27 mm · 1270 µm · 50.0 mil" for a length in pixels. */
export function fmtLength(px: number, pxPerMm: number | null): string {
  if (!pxPerMm) return `${px.toFixed(1)} px`;
  const mm = px / pxPerMm;
  return `${mm < 1 ? (mm * 1000).toFixed(0) + " µm" : mm.toFixed(3) + " mm"} · ${(mm / 0.0254).toFixed(1)} mil`;
}
