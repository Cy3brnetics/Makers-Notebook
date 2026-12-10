/** How to show a file's bytes at a past revision (read-only viewer). */
export type FileVersionView =
  | { kind: "missing" }
  | { kind: "binary"; size: number }
  | { kind: "text"; text: string; size: number; truncated: boolean };

/** Text past this many bytes is cut off in the viewer (the size is still reported). */
export const VIEW_LIMIT = 2 * 1024 * 1024;

/**
 * Decode `vcs_file_at` output. Binary = a NUL byte in the first 8 KiB or bytes
 * that are not valid UTF-8; binaries are described by size, never rendered.
 */
export function fileVersionView(at: { exists: boolean; data: string | null }, limit = VIEW_LIMIT): FileVersionView {
  if (!at.exists || at.data === null) return { kind: "missing" };
  const raw = atob(at.data);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  const size = bytes.length;
  if (bytes.subarray(0, 8192).includes(0)) return { kind: "binary", size };
  const truncated = size > limit;
  try {
    // stream: true keeps a multi-byte character split by the cut from counting as invalid.
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, limit), { stream: truncated });
    return { kind: "text", text, size, truncated };
  } catch {
    return { kind: "binary", size };
  }
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}
