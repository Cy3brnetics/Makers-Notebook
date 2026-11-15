// Minimal one-page PDF around a JPEG (DCTDecode), for exports such as the
// mindmap. The page is sized to the image at `dpi`.

const enc = new TextEncoder();

export function imagePdf(jpeg: Uint8Array, widthPx: number, heightPx: number, dpi = 144): Uint8Array {
  const w = +((widthPx * 72) / dpi).toFixed(2);
  const h = +((heightPx * 72) / dpi).toFixed(2);
  const content = `q ${w} 0 0 ${h} 0 0 cm /Im0 Do Q`;
  const parts: Uint8Array[] = [];
  const offsets: number[] = [];
  let len = 0;
  const push = (b: Uint8Array) => {
    parts.push(b);
    len += b.length;
  };
  const obj = (n: number, body: string | Uint8Array[], ) => {
    offsets[n] = len;
    if (typeof body === "string") push(enc.encode(`${n} 0 obj\n${body}\nendobj\n`));
    else {
      push(enc.encode(`${n} 0 obj\n`));
      body.forEach(push);
      push(enc.encode(`\nendobj\n`));
    }
  };
  push(enc.encode("%PDF-1.4\n%âãÏÓ\n"));
  obj(1, "<< /Type /Catalog /Pages 2 0 R >>");
  obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
  obj(3, `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${w} ${h}] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>`);
  obj(4, `<< /Length ${content.length} >>\nstream\n${content}\nendstream`);
  obj(5, [enc.encode(`<< /Type /XObject /Subtype /Image /Width ${widthPx} /Height ${heightPx} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${jpeg.length} >>\nstream\n`), jpeg, enc.encode("\nendstream")]);
  obj(6, `<< /Producer (Maker's Notebook) >>`);
  const xref = len;
  const rows = ["0000000000 65535 f "].concat(offsets.slice(1).map((o) => `${String(o).padStart(10, "0")} 00000 n `));
  push(enc.encode(`xref\n0 ${rows.length}\n${rows.join("\n")}\ntrailer\n<< /Size ${rows.length} /Root 1 0 R /Info 6 0 R >>\nstartxref\n${xref}\n%%EOF\n`));
  const out = new Uint8Array(len);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

export function toBase64(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
  return btoa(s);
}
