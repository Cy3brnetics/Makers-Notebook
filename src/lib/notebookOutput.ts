// Output fences can also be handwritten or imported from another project.
export function renderNotebookOutput(attrs: string, content: string): string | undefined {
  const fields = attrs.split(/\s+/);
  const payload = content.trim();
  if (fields.includes("format=image")) {
    if (payload.length <= 1_048_576 && /^data:image\/(?:png|jpeg|webp);base64,[A-Za-z0-9+/]+=*$/u.test(payload)) {
      return `<img alt="Cell output" style="max-width:100%" src="${payload}">`;
    }
  } else if (fields.includes("format=plot") && payload.length <= 131072) {
    let samples: unknown;
    try { samples = JSON.parse(payload); } catch { return; }
    if (!Array.isArray(samples) || samples.length < 2 || samples.length > 4096 || !samples.every(Number.isFinite)) return;
    // Normalize first so the range stays finite even for opposing extreme values.
    const scale = Math.max(...samples.map(Math.abs)) || 1;
    const values = samples.map(value => value / scale);
    const low = Math.min(...values);
    const range = Math.max(...values) - low;
    const points = values.map((value, i) => {
      const x = 4 + 392 * i / (values.length - 1);
      const y = range ? 156 - 152 * ((value - low) / range) : 80;
      return `${x.toFixed(2)},${y.toFixed(2)}`;
    });
    return `<svg viewBox="0 0 400 160" role="img" aria-label="Line plot of ${values.length} samples"><polyline fill="none" stroke="currentColor" stroke-width="2" points="${points.join(" ")}"/></svg>`;
  }
}
