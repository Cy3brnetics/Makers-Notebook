// Serial in the browser version. Four transports behind one set of
// `serial_*` commands, chosen by the port name's prefix:
//
//   usb-serial:N  Web Serial API (Chromium desktop; Android Chrome 138+)
//   webusb:N      WebUSB CDC-ACM driver (boards with native USB: RP2040,
//                 ESP32-S2/S3/C3, SAMD, STM32 VCP, Arduino Leonardo/R4)
//   webhid:N      WebHID CP2110 HID-to-UART bridge (Silicon Labs AN434;
//                 used by UNI-T meters and some adapters)
//   server:PATH   the server's serial proxy over a WebSocket
//
// Everything is feature-detected; browsers without these APIs (Safari,
// Firefox) can still use the server proxy.
import { backend } from "./backend";
import { emitLocal } from "./event";

/* eslint-disable @typescript-eslint/no-explicit-any */
type Nav = Navigator & { serial?: any; usb?: any; hid?: any; bluetooth?: any };
const nav = (): Nav => navigator as Nav;

export function webHardware(): { serial: boolean; usb: boolean; hid: boolean; bluetooth: boolean; secure: boolean } {
  const n = nav();
  return { serial: !!n.serial, usb: !!n.usb, hid: !!n.hid, bluetooth: !!n.bluetooth, secure: window.isSecureContext };
}

export interface PlotValue {
  label: string | null;
  value: number;
}

/** Arduino Serial Plotter format (same rules as mn-serial's parse_plot_line). */
export function parsePlotLine(line: string): PlotValue[] {
  const out: PlotValue[] = [];
  for (const tok of line.split(/[,\t ]/).filter((t) => t !== "")) {
    const i = tok.lastIndexOf(":");
    const [label, num] = i > 0 ? [tok.slice(0, i), tok.slice(i + 1)] : [null, tok];
    const v = num.trim() === "" ? NaN : Number(num);
    if (!Number.isFinite(v) || !/^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$|^[+-]?(inf|nan)$/i.test(num)) return [];
    out.push({ label, value: v });
  }
  return out;
}

/** Split bytes into lines (LF, optional CR), capping runaway lines. */
export class LineFramer {
  private buf = "";
  private dec = new TextDecoder("utf-8", { fatal: false });
  constructor(private max = 4096) {}
  push(b: Uint8Array): string[] {
    this.buf += this.dec.decode(b, { stream: true });
    const out: string[] = [];
    let i: number;
    while ((i = this.buf.indexOf("\n")) >= 0) {
      out.push(this.buf.slice(0, i).replace(/\r$/, ""));
      this.buf = this.buf.slice(i + 1);
    }
    if (this.buf.length > this.max) {
      out.push(this.buf);
      this.buf = "";
    }
    return out;
  }
}

interface Transport {
  write(b: Uint8Array): Promise<void>;
  signals?(dtr: boolean | null, rts: boolean | null): Promise<void>;
  close(): Promise<void>;
}

let session: { port: string; baud: number; t: Transport } | null = null;
let closing = false;

function emitLine(text: string): void {
  emitLocal("serial://event", { type: "line", text, plot: parsePlotLine(text), t: Date.now() });
}

function disconnected(reason: string): void {
  if (closing) return;
  session = null;
  emitLocal("serial://event", { type: "disconnected", reason });
}

function feeder(): (b: Uint8Array) => void {
  const f = new LineFramer();
  let first = true;
  return (b) => {
    const lines = f.push(b);
    // The open can land mid-line; drop that first fragment like the desktop does.
    if (first && lines.length) {
      first = false;
      lines.shift();
    }
    for (const l of lines) emitLine(l);
  };
}

// ------------------------------------------------------------- Web Serial

async function openWebSerial(port: any, baud: number): Promise<Transport> {
  await port.open({ baudRate: baud, bufferSize: 65536 });
  const feed = feeder();
  let reader: any = null;
  const loop = (async () => {
    while (port.readable) {
      reader = port.readable.getReader();
      try {
        for (;;) {
          const { value, done } = await reader.read();
          if (done) return;
          if (value) feed(value);
        }
      } catch (e) {
        disconnected(`port closed: ${e}`);
        return;
      } finally {
        reader.releaseLock();
      }
    }
  })();
  return {
    async write(b) {
      const w = port.writable.getWriter();
      try {
        await w.write(b);
      } finally {
        w.releaseLock();
      }
    },
    async signals(dtr, rts) {
      const s: Record<string, boolean> = {};
      if (dtr !== null) s.dataTerminalReady = dtr;
      if (rts !== null) s.requestToSend = rts;
      await port.setSignals(s);
    },
    async close() {
      await reader?.cancel().catch(() => undefined);
      await loop.catch(() => undefined);
      await port.close().catch(() => undefined);
    },
  };
}

// ------------------------------------------------------------- WebUSB CDC-ACM

export function cdcInterfaces(dev: any): { comm: number | null; data: number; epIn: number; epOut: number; packet: number } | null {
  const cfg = dev.configuration ?? dev.configurations?.[0];
  if (!cfg) return null;
  let comm: number | null = null;
  for (const i of cfg.interfaces) {
    const a = i.alternates?.[0] ?? i.alternate;
    if (a?.interfaceClass === 0x02 && comm === null) comm = i.interfaceNumber;
  }
  for (const i of cfg.interfaces) {
    const a = i.alternates?.[0] ?? i.alternate;
    if (a?.interfaceClass !== 0x0a) continue;
    const epIn = a.endpoints.find((e: any) => e.direction === "in" && e.type === "bulk");
    const epOut = a.endpoints.find((e: any) => e.direction === "out" && e.type === "bulk");
    if (epIn && epOut) return { comm, data: i.interfaceNumber, epIn: epIn.endpointNumber, epOut: epOut.endpointNumber, packet: epIn.packetSize || 64 };
  }
  return null;
}

/** CDC SET_LINE_CODING payload: baud (LE u32), 1 stop bit, no parity, 8 data bits. */
export function lineCoding(baud: number): Uint8Array {
  return new Uint8Array([baud & 0xff, (baud >> 8) & 0xff, (baud >> 16) & 0xff, (baud >>> 24) & 0xff, 0, 0, 8]);
}

async function openWebUsb(dev: any, baud: number): Promise<Transport> {
  await dev.open();
  if (dev.configuration === null) await dev.selectConfiguration(1);
  const c = cdcInterfaces(dev);
  if (!c) {
    await dev.close();
    throw "This USB device has no CDC serial interface. Boards with a CH340, CP210x or FTDI chip need Web Serial (Chrome/Edge on a computer) or the server.";
  }
  if (c.comm !== null) await dev.claimInterface(c.comm).catch(() => undefined);
  await dev.claimInterface(c.data);
  const ctl = c.comm ?? c.data;
  const setup = (request: number, value: number) => ({ requestType: "class", recipient: "interface", request, value, index: ctl });
  await dev.controlTransferOut(setup(0x20, 0), lineCoding(baud)).catch(() => undefined);
  let dtr = true, rts = false;
  const lines = () => dev.controlTransferOut(setup(0x22, (dtr ? 1 : 0) | (rts ? 2 : 0)));
  await lines().catch(() => undefined);
  const feed = feeder();
  let stop = false;
  void (async () => {
    while (!stop) {
      try {
        const r = await dev.transferIn(c.epIn, c.packet * 8);
        if (r.data?.byteLength) feed(new Uint8Array(r.data.buffer, r.data.byteOffset, r.data.byteLength));
      } catch (e) {
        if (!stop) disconnected(`USB device: ${e}`);
        return;
      }
    }
  })();
  return {
    async write(b) {
      await dev.transferOut(c.epOut, b);
    },
    async signals(d, r) {
      if (d !== null) dtr = d;
      if (r !== null) rts = r;
      await lines();
    },
    async close() {
      stop = true;
      await dev.releaseInterface(c.data).catch(() => undefined);
      if (c.comm !== null) await dev.releaseInterface(c.comm).catch(() => undefined);
      await dev.close().catch(() => undefined);
    },
  };
}

// ------------------------------------------------------------- WebHID CP2110

export const CP2110 = { vendorId: 0x10c4, productId: 0xea80 };

/** AN434 "Set UART Config" (report 0x50): baud (BE u32), no parity, no flow control, 8 data bits, 1 stop bit. */
export function cp2110Config(baud: number): Uint8Array {
  return new Uint8Array([(baud >>> 24) & 0xff, (baud >> 16) & 0xff, (baud >> 8) & 0xff, baud & 0xff, 0x00, 0x00, 0x03, 0x00]);
}

async function openCp2110(dev: any, baud: number): Promise<Transport> {
  if (!dev.opened) await dev.open();
  await dev.sendFeatureReport(0x41, new Uint8Array([0x01])); // UART enable
  await dev.sendFeatureReport(0x50, cp2110Config(baud));
  await dev.sendFeatureReport(0x43, new Uint8Array([0x03])).catch(() => undefined); // purge FIFOs
  const feed = feeder();
  const onReport = (e: any) => {
    // Data reports use the report ID as the byte count (1–63).
    if (e.reportId >= 1 && e.reportId <= 63) feed(new Uint8Array(e.data.buffer, e.data.byteOffset, Math.min(e.reportId, e.data.byteLength)));
  };
  dev.addEventListener("inputreport", onReport);
  return {
    async write(b) {
      for (let i = 0; i < b.length; i += 63) {
        const chunk = b.subarray(i, i + 63);
        await dev.sendReport(chunk.length, chunk);
      }
    },
    async close() {
      dev.removeEventListener("inputreport", onReport);
      await dev.sendFeatureReport(0x41, new Uint8Array([0x00])).catch(() => undefined);
      await dev.close().catch(() => undefined);
    },
  };
}

// ------------------------------------------------------------- server proxy

async function openServer(port: string, baud: number): Promise<Transport> {
  const url = `${location.origin.replace(/^http/, "ws")}/api/serial?port=${encodeURIComponent(port)}&baud=${baud}`;
  const ws = new WebSocket(url);
  let canWrite = false;
  await new Promise<void>((ok, err) => {
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.type === "open") {
        canWrite = !!m.write;
        ok();
      } else if (m.type === "error") err(m.message);
    };
    ws.onerror = () => err("the server refused the serial connection (sign in as a Maker or Admin, and check the port is free)");
    ws.onclose = () => err("the server closed the serial connection");
  });
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.type === "line") emitLocal("serial://event", m);
    else if (m.type === "disconnected") disconnected(m.reason);
    else if (m.type === "error") void import("../state.svelte").then((s) => s.toast(`Serial: ${m.message}`, "error", 6000));
  };
  ws.onclose = () => disconnected("the server closed the connection");
  const send = (v: unknown) => {
    if (!canWrite) throw "Sending to a server port needs the Admin role (Makers can monitor).";
    ws.send(JSON.stringify(v));
  };
  return {
    async write(b) {
      send({ write: new TextDecoder().decode(b) });
    },
    async signals(dtr, rts) {
      send({ lines: { dtr, rts } });
    },
    async close() {
      ws.onclose = null;
      ws.close();
    },
  };
}

// ------------------------------------------------------------- devices

async function devices(): Promise<{ name: string; kind: string; vid: number | null; pid: number | null; product: string | null; ref: any }[]> {
  const n = nav();
  const out: { name: string; kind: string; vid: number | null; pid: number | null; product: string | null; ref: any }[] = [];
  if (n.serial) {
    const ports = await n.serial.getPorts().catch(() => []);
    ports.forEach((p: any, i: number) => {
      const info = p.getInfo?.() ?? {};
      out.push({ name: `usb-serial:${i}`, kind: "WebSerial", vid: info.usbVendorId ?? null, pid: info.usbProductId ?? null, product: info.usbVendorId ? null : "Bluetooth or built-in serial", ref: p });
    });
  }
  if (n.usb) {
    const devs = await n.usb.getDevices().catch(() => []);
    devs.forEach((d: any, i: number) => out.push({ name: `webusb:${i}`, kind: "WebUSB", vid: d.vendorId, pid: d.productId, product: d.productName ?? null, ref: d }));
  }
  if (n.hid) {
    const devs = await n.hid.getDevices().catch(() => []);
    devs
      .filter((d: any) => d.vendorId === CP2110.vendorId && d.productId === CP2110.productId)
      .forEach((d: any, i: number) => out.push({ name: `webhid:${i}`, kind: "WebHID", vid: d.vendorId, pid: d.productId, product: d.productName ?? "CP2110", ref: d }));
  }
  return out;
}

/** Ask the browser for access to a new device (needs a click). */
export async function requestDevice(kind: "serial" | "usb" | "hid"): Promise<void> {
  const n = nav();
  if (kind === "serial") await n.serial.requestPort();
  else if (kind === "usb") await n.usb.requestDevice({ filters: [{ classCode: 0x02 }, { classCode: 0x0a }, { classCode: 0xef }] });
  else await n.hid.requestDevice({ filters: [CP2110] });
}

export function isSerialCmd(cmd: string): boolean {
  return cmd.startsWith("serial_");
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export async function serialInvoke(cmd: string, a: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "serial_ports": {
      const local = (await devices()).map((d) => ({ name: d.name, kind: d.kind, vid: d.vid, pid: d.pid, manufacturer: null, product: d.product, serial_number: null }));
      if (backend.mode === "server" && backend.me && backend.me.role !== "guest") {
        try {
          const r = await fetch("/api/invoke/serial_ports", { method: "POST", headers: { "content-type": "application/json", "x-mn-csrf": "1" }, body: "{}" });
          if (r.ok) for (const p of await r.json()) local.push({ ...p, name: `server:${p.name}`, kind: `Server ${p.kind ?? ""}`.trim() });
        } catch {
          /* server ports unavailable */
        }
      }
      return local;
    }
    case "serial_open": {
      const port = a.port as string, baud = a.baud as number;
      if (session) await serialInvoke("serial_close", {});
      let t: Transport;
      if (port.startsWith("server:")) t = await openServer(port.slice(7), baud);
      else {
        const d = (await devices()).find((x) => x.name === port);
        if (!d) throw `${port} is not available: use "Add USB device…" to give this page access`;
        t = d.kind === "WebSerial" ? await openWebSerial(d.ref, baud) : d.kind === "WebUSB" ? await openWebUsb(d.ref, baud) : await openCp2110(d.ref, baud);
      }
      session = { port, baud, t };
      return null;
    }
    case "serial_close": {
      const s = session;
      session = null;
      if (s) {
        closing = true;
        try {
          await s.t.close();
        } finally {
          closing = false;
        }
      }
      return null;
    }
    case "serial_write":
      if (!session) throw "no serial port is open";
      await session.t.write(new TextEncoder().encode(a.data as string));
      return null;
    case "serial_lines":
      if (!session?.t.signals) throw "this connection can't set DTR/RTS";
      await session.t.signals((a.dtr as boolean | null) ?? null, (a.rts as boolean | null) ?? null);
      return null;
    case "serial_reset":
      // Same pulse as the desktop: DTR low + RTS high, then release.
      if (!session?.t.signals) throw "this connection can't reset the board";
      await session.t.signals(false, true);
      await sleep(100);
      await session.t.signals(true, false);
      return null;
    case "serial_status":
      return session ? { port: session.port, baud: session.baud } : null;
  }
  throw `${cmd} is not available in the browser version`;
}
