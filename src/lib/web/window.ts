// Browser stand-in for @tauri-apps/api/window.
type CloseCb = (e: { preventDefault(): void }) => void | Promise<void>;

export function getCurrentWindow() {
  return {
    async onCloseRequested(cb: CloseCb): Promise<() => void> {
      // Best effort: beforeunload can't wait for async work, so start it
      // (autosave writes) and let the page go.
      const h = () => void cb({ preventDefault() {} });
      window.addEventListener("pagehide", h);
      return () => window.removeEventListener("pagehide", h);
    },
    async setTitle(t: string): Promise<void> {
      document.title = t;
    },
    async close(): Promise<void> {
      window.close();
    },
  };
}
