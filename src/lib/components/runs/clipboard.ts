// Copy text, saying whether it worked (the clipboard can be missing or refuse).
export async function copyText(text: string, clip: Pick<Clipboard, "writeText"> | undefined = globalThis.navigator?.clipboard): Promise<boolean> {
  if (!clip) return false;
  try {
    await clip.writeText(text);
    return true;
  } catch {
    return false;
  }
}
