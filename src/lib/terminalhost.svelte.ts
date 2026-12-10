// Keep xterm's DOM, scrollback and PTY together when a layout move remounts its host.
import { mount, unmount } from "svelte";
import TerminalPanel from "./components/TerminalPanel.svelte";

function createPanel(visible: boolean) {
  const target = document.createElement("div");
  target.style.height = "100%";
  const props = $state({ visible });
  const component = mount(TerminalPanel, { target, props });
  return { target, props, component };
}

const panels = new Map<number, ReturnType<typeof createPanel>>();

export function terminalHost(host: HTMLElement, options: { id: number; visible: boolean }) {
  const { id } = options;
  const panel = panels.get(id) ?? createPanel(options.visible);
  panels.set(id, panel);
  host.append(panel.target);
  panel.props.visible = options.visible;
  return {
    update(next: typeof options) {
      panel.props.visible = next.visible;
    },
    destroy() {
      // A move creates the destination host in this same Svelte update.
      queueMicrotask(() => {
        if (panel.target.parentElement !== host) return;
        panels.delete(id);
        void unmount(panel.component);
      });
    },
  };
}
