// Typed wrappers for the transfer, OTA, slicer and printer commands (src-tauri/src/transfer.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface Job { id: number; kind: "download" | "install" | "ota" | "remote" | "landrop"; label: string; state: "queued" | "running" | "done" | "failed" | "cancelled"; done: number; total: number | null; error: string | null; result: string | null; created_ms: number }
export interface Device { kind: "arduino" | "http"; name: string; host: string; addresses: string[]; port: number; board: string | null; needs_password: boolean }
export interface Slicer { id: string; label: string; path: string }
export interface GcodeSummary { slicer: string | null; print_time_s: number | null; filament_mm: number | null; filament_g: number | null; layers: number | null; nozzle_temp: number | null; bed_temp: number | null; layer_height: number | null; material: string | null }
export interface SlicedFile { path: string; modified_ms: number; bytes: number; summary: GcodeSummary | null }
export type PrinterKind = "moonraker" | "octoprint" | "bambu";
export interface PrinterView { name: string; kind: PrinterKind; url: string; has_key: boolean; snapshot_url: string | null; spool_slot: string | null; serial: string | null; cert_sha256: string | null }
export interface PrinterConfig { name: string; kind: PrinterKind; url: string; api_key?: string | null; snapshot_url?: string | null; spool_slot?: string | null; serial?: string | null; cert_sha256?: string | null }

export type Endpoint =
  | { kind: "ftp"; host: string; port?: number | null; user?: string | null; password?: string | null; tls: "none" | "explicit" }
  | { kind: "webdav"; url: string; user?: string | null; password?: string | null }
  | { kind: "s3"; endpoint: string; region: string; bucket: string; access_key: string; secret_key?: string | null; path_style: boolean }
  | { kind: "tftp"; host: string; port?: number | null }
  | { kind: "rsync"; target: string };
export interface EndpointView { name: string; endpoint: Endpoint; has_secret: boolean }
export interface RemoteEntry { name: string; path: string; size: number | null; is_dir: boolean }
export interface TftpStatus { address: string; dir: string; allow_write: boolean }
export interface Broker { host: string; port?: number | null; tls: boolean; user?: string | null; password?: string | null }
export interface MqttMessage { topic: string; payload: string; retained: boolean; bytes: number }
export interface LandropStatus { name: string; fingerprint: string; receiving: boolean; port: number | null; dir: string | null; mdns_error: string | null }
export interface LandropPeer { name: string; fingerprint: string; addresses: string[]; port: number }
export interface OfferFile { name: string; size: number; sha256: string }
export interface IncomingOffer { from: { name: string; fingerprint: string }; address: string; code: string; files: OfferFile[]; total: number }

export const hubApi = {
  endpoints: () => invoke<EndpointView[]>("endpoint_list"),
  endpointSave: (name: string, endpoint: Endpoint) => invoke<void>("endpoint_save", { name, endpoint }),
  endpointRemove: (name: string) => invoke<void>("endpoint_remove", { name }),
  browse: (name: string, dir: string) => invoke<RemoteEntry[]>("endpoint_browse", { name, dir }),
  get: (name: string, remote: string, dest: string) => invoke<Job>("endpoint_get", { name, remote, dest }),
  put: (name: string, src: string, remote: string) => invoke<Job>("endpoint_put", { name, src, remote }),
  rsyncAvailable: () => invoke<boolean>("rsync_available"),
  tftpStatus: () => invoke<TftpStatus | null>("tftp_status"),
  tftpStart: (dir: string, port: number | null, allowWrite: boolean, bindAll: boolean) => invoke<TftpStatus>("tftp_start", { dir, port, allowWrite, bindAll }),
  tftpStop: () => invoke<void>("tftp_stop"),
  mqttPublish: (broker: Broker, topic: string, payload: string, qos: number, retain: boolean) => invoke<void>("mqtt_publish", { broker, topic, payload, qos, retain }),
  mqttSubscribe: (broker: Broker, filters: string[]) => invoke<number>("mqtt_subscribe", { broker, filters }),
  mqttUnsubscribe: (id: number) => invoke<void>("mqtt_unsubscribe", { id }),
  landrop: () => invoke<LandropStatus>("landrop_status"),
  landropName: (name: string) => invoke<void>("landrop_set_name", { name }),
  landropReceive: (enable: boolean) => invoke<LandropStatus>("landrop_receive", { enable }),
  landropAnswer: (id: number, accept: boolean) => invoke<void>("landrop_answer", { id, accept }),
  landropPeers: (waitMs?: number) => invoke<LandropPeer[]>("landrop_peers", { waitMs }),
  landropSend: (address: string, files: string[]) => invoke<Job>("landrop_send", { address, files }),
};

export const onMqtt = (f: (id: number, m: MqttMessage) => void): Promise<UnlistenFn> => listen<{ id: number; message: MqttMessage }>("mqtt://message", (e) => f(e.payload.id, e.payload.message));
export const onMqttClosed = (f: (id: number, error: string | null) => void): Promise<UnlistenFn> => listen<{ id: number; error: string | null }>("mqtt://closed", (e) => f(e.payload.id, e.payload.error));
export const onTftp = (f: (e: { peer: string; file: string; direction: string; ok: boolean; bytes: number; error: string | null }) => void): Promise<UnlistenFn> => listen("tftp://event", (e) => f(e.payload as never));
export const onOffer = (f: (id: number, o: IncomingOffer) => void): Promise<UnlistenFn> => listen<{ id: number; offer: IncomingOffer }>("landrop://offer", (e) => f(e.payload.id, e.payload.offer));
export const onReceived = (f: (r: { id: number; saved?: string[]; error?: string }) => void): Promise<UnlistenFn> => listen("landrop://received", (e) => f(e.payload as never));
export const onCode = (f: (r: { job: number; peer: { name: string; fingerprint: string }; code: string }) => void): Promise<UnlistenFn> => listen("landrop://code", (e) => f(e.payload as never));
export type PrintState = "offline" | "standby" | "printing" | "paused" | "complete" | "cancelled" | "error";
export interface PrinterStatus { state: PrintState; file: string | null; progress: number | null; print_duration_s: number | null; filament_mm: number | null; layer: number | null; total_layers: number | null; extruder: [number, number] | null; bed: [number, number] | null; message: string | null }

export const xferApi = {
  list: () => invoke<Job[]>("transfer_list"),
  cancel: (id: number) => invoke<void>("transfer_cancel", { id }),
  retry: (id: number) => invoke<void>("transfer_retry", { id }),
  clear: () => invoke<void>("transfer_clear"),
  download: (url: string, dest: string, target: "project" | "tools", sha256: string | null, extract: boolean) => invoke<Job>("transfer_download", { url, dest, target, sha256, extract }),
  installArduinoCli: () => invoke<Job>("transfer_install_arduino_cli"),
  lastBuild: () => invoke<string | null>("transfer_last_build"),
  discover: (waitMs = 2500) => invoke<Device[]>("ota_discover", { waitMs }),
  ota: (method: "espota" | "elegantota" | "multipart", host: string, port: number | null, url: string | null, image: string, password: string | null, user: string | null, filesystem: boolean) =>
    invoke<Job>("ota_upload", { method, host, port, url, image, password, user, filesystem }),
  slicers: () => invoke<Slicer[]>("slicer_detect"),
  slicerOpen: (path: string, slicerId: string | null) => invoke<number>("slicer_open", { path, slicerId }),
  slicerRecent: (sinceMs: number) => invoke<SlicedFile[]>("slicer_recent", { sinceMs }),
  gcodeSummary: (path: string) => invoke<GcodeSummary>("gcode_summary", { path }),
  printers: () => invoke<PrinterView[]>("printer_list"),
  printerSave: (cfg: PrinterConfig) => invoke<void>("printer_save", { cfg }),
  printerRemove: (name: string) => invoke<void>("printer_remove", { name }),
  printerStatus: () => invoke<Record<string, PrinterStatus>>("printer_status"),
  printerStart: (name: string, path: string) => invoke<void>("printer_start_job", { name, path, confirmed: true }),
};

export const onTransfer = (f: (j: Job) => void): Promise<UnlistenFn> => listen<Job>("transfer://update", (e) => f(e.payload));
export const onPrinterStatus = (f: (name: string, s: PrinterStatus) => void): Promise<UnlistenFn> =>
  listen<{ name: string; status: PrinterStatus }>("printer://status", (e) => f(e.payload.name, e.payload.status));
export const onBuildLog = (f: (path: string) => void): Promise<UnlistenFn> => listen<{ path: string }>("printer://build-log", (e) => f(e.payload.path));

export function bytes(n: number | null | undefined): string {
  if (n == null) return "?";
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MiB`;
  return `${(n / 1024 ** 3).toFixed(2)} GiB`;
}

export function duration(s: number | null | undefined): string {
  if (s == null) return "–";
  const h = Math.floor(s / 3600);
  const m = Math.round((s % 3600) / 60);
  return h ? `${h} h ${m} min` : `${m} min`;
}

/** The slicer header of a G-code file as label/value rows; fields the slicer did not write are left out. */
export function summaryRows(s: GcodeSummary): [string, string][] {
  const rows: [string, string][] = [];
  const num = (n: number) => Number(n.toPrecision(4)).toString();
  if (s.slicer) rows.push(["slicer", s.slicer]);
  if (s.print_time_s != null) rows.push(["print time", duration(s.print_time_s)]);
  const fil = [s.filament_mm != null ? `${(s.filament_mm / 1000).toFixed(2)} m` : null, s.filament_g != null ? `${num(s.filament_g)} g` : null].filter(Boolean);
  if (fil.length) rows.push(["filament", fil.join(" · ")]);
  if (s.layers != null) rows.push(["layers", s.layer_height != null ? `${s.layers} × ${num(s.layer_height)} mm` : String(s.layers)]);
  if (s.nozzle_temp != null || s.bed_temp != null) rows.push(["temperatures", `${s.nozzle_temp ?? "?"} / ${s.bed_temp ?? "?"} °C`]);
  if (s.material) rows.push(["material", s.material]);
  return rows;
}

/** Model files a slicer opens. */
export function sliceable(path: string): boolean {
  return /\.(stl|3mf|obj|step|stp|amf)$/i.test(path);
}
