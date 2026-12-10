// Import the native IPC implementation directly because the notebook uses its web backend.
import { invoke } from "../node_modules/@tauri-apps/api/core.js";

function serial<T>(cmd: string, args: Record<string, unknown>) {
  return invoke<T>("plugin:serialplugin|" + cmd, args);
}

class AndroidPort {
  readable?: ReadableStream<Uint8Array>;
  writable?: WritableStream<Uint8Array>;
  constructor(private path: string, private info: Record<string, string>) {}

  getInfo() {
    return { usbVendorId: Number(this.info.vid) || undefined, usbProductId: Number(this.info.pid) || undefined };
  }

  async open({ baudRate }: { baudRate: number }) {
    const path = this.path;
    await serial("open", { path, baudRate });
    let reading = true;
    this.readable = new ReadableStream({
      async pull(controller) {
        let bytes: number[];
        try {
          bytes = await serial<number[]>("read_binary", { path, size: 4096, timeout: 100 });
        } catch (error) {
          if (!reading) return;
          if (!/no data received within/i.test(String(error))) throw error;
          bytes = [];
        }
        if (reading && bytes.length) controller.enqueue(Uint8Array.from(bytes));
        else if (reading) controller.enqueue(new Uint8Array());
      },
      cancel() { reading = false; },
    });
    this.writable = new WritableStream({
      async write(bytes) {
        let offset = 0;
        while (offset < bytes.length) {
          const count = await serial<number>("write_binary", { path, value: Array.from(bytes.subarray(offset)) });
          if (count <= 0) throw new Error("USB serial write stalled");
          offset += count;
        }
      },
    });
  }
  async setSignals(s: { dataTerminalReady?: boolean; requestToSend?: boolean }) {
    if (s.dataTerminalReady !== undefined) await serial("write_data_terminal_ready", { path: this.path, level: s.dataTerminalReady });
    if (s.requestToSend !== undefined) await serial("write_request_to_send", { path: this.path, level: s.requestToSend });
  }
  async close() {
    await serial("close", { path: this.path });
    this.readable = this.writable = undefined;
  }
}

async function getPorts() {
  const ports = await serial<Record<string, Record<string, string>>>("available_ports", {});
  return Object.keys(ports).sort().map(path => new AndroidPort(path, ports[path]));
}

Object.defineProperty(navigator, "serial", { configurable: true, value: {
  getPorts,
  async requestPort() {
    const ports = await getPorts();
    if (!ports.length) throw new Error("No USB serial device connected");
    // The monitor's port selector chooses the device. Android asks for access on open.
    return ports[0];
  },
} });

const scan = document.createElement("button");
scan.textContent = "Scan barcode";
scan.hidden = true;
scan.style.cssText = "position:fixed;right:1rem;bottom:1rem;z-index:1000";
document.body.append(scan);
type Entry = HTMLInputElement | HTMLTextAreaElement;
let target: Entry | undefined;

function entry(el: EventTarget | null): el is Entry {
  return (el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && ["text","search","url","tel"].includes(el.type))) && !el.disabled && !el.readOnly;
}
document.addEventListener("focusin", e => {
  if (e.target === scan) return;
  target = entry(e.target) ? e.target : undefined;
  scan.hidden = !target;
});
scan.onclick = async () => {
  const field = target;
  if (!field?.isConnected) return;
  scan.disabled = true;
  try {
    const permission = await invoke<{camera: string}>("plugin:barcode-scanner|request_permissions");
    if (permission.camera !== "granted") throw new Error("Camera permission is required to scan");
    const result = await invoke<{content: string}>("plugin:barcode-scanner|scan", { windowed: false });
    if (field.isConnected) {
      field.setRangeText(result.content, field.selectionStart ?? field.value.length, field.selectionEnd ?? field.value.length, "end");
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.focus();
    }
  } catch (error) {
    if (!/cancel/i.test(String(error))) window.alert(String(error));
  } finally {
    scan.disabled = false;
  }
};
