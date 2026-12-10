// Typed wrappers for the inventory commands (src-tauri/src/inventory.rs).
import { invoke } from "@tauri-apps/api/core";
import { notifyInventory } from "./appevents";

/** Run an import, then tell any open Inventory column to reload. */
function refreshing<T>(p: Promise<T>): Promise<T> {
  return p.then((r) => { notifyInventory(); return r; });
}

export interface Part {
  id: number;
  sku: string;
  mpn: string | null;
  manufacturer: string | null;
  name: string;
  category: string;
  package: string | null;
  description: string | null;
  datasheet_url: string | null;
  lifecycle: string;
  unit_cost: number | null;
  min_stock: number;
  msl: string | null;
  value_text: string | null;
  value: number | null;
  unit: string | null;
  tolerance_pct: number | null;
  voltage_v: number | null;
  power_w: number | null;
  dielectric: string | null;
  thread: string | null;
  length_mm: number | null;
  pin_group: string | null;
  params: Record<string, unknown>;
}
export interface PartInput {
  sku: string;
  name: string;
  category: string;
  mpn?: string | null;
  manufacturer?: string | null;
  package?: string | null;
  description?: string | null;
  datasheet_url?: string | null;
  lifecycle?: string | null;
  unit_cost?: number | null;
  min_stock?: number | null;
  msl?: string | null;
  value?: string | null;
  tolerance_pct?: number | null;
  voltage_v?: number | null;
  power_w?: number | null;
  dielectric?: string | null;
  fastener?: string | null;
  pin_group?: string | null;
}
export interface StockRow { part: Part; on_hand: number; reserved: number; available: number; locations: string[]; low: boolean }
export interface Lot {
  id: number;
  part_id: number;
  sku: string;
  location: string | null;
  quantity: number;
  unit_cost: number | null;
  lot_code: string | null;
  date_code: string | null;
  distributor: string | null;
  order_id: string | null;
  received_ms: number;
  opened_ms: number | null;
  exposure_ms: number;
  expires_ms: number | null;
}
export interface LotInput { sku: string; quantity: number; location?: string | null; unit_cost?: number | null; lot_code?: string | null; date_code?: string | null; distributor?: string | null; expires_ms?: number | null; opened?: boolean }
export interface MslStatus { lot_id: number; sku: string; level: string; open: boolean; exposure_h: number; floor_life_h: number | null; remaining_h: number | null; state: "ok" | "open" | "warning" | "expired" }
export interface LedgerEntry { id: number; lot_id: number | null; delta: number; balance: number; reason: string; project: string | null; ts_ms: number }
export interface PartDetail { stock: StockRow; lots: Lot[]; msl: MslStatus[]; ledger: LedgerEntry[] }
export interface Grid { x: number; y: number; w: number; h: number; height_u?: number | null }
export interface Location { id: number; path: string; kind: string; grid: Grid | null; plate: [number, number] | null; led_index: number | null; label: string | null }
export interface LocationInput { path: string; kind?: string | null; grid?: Grid | null; plate?: [number, number] | null; led_index?: number | null; label?: string | null }
export type PartKey = { by: "sku" | "mpn"; id: string };
export interface PlanLine {
  key: PartKey;
  sku: string | null;
  name: string | null;
  per_unit: number;
  need: number;
  on_hand: number;
  reserved_other: number;
  available: number;
  short: number;
  units_possible: number | null;
  unit_cost: number | null;
  line_cost: number | null;
  lifecycle: string | null;
  sources: string[];
}
export interface Plan {
  units: number;
  max_units: number;
  lines: PlanLine[];
  bottlenecks: string[];
  unknown: string[];
  unit_cost: number;
  cost_unknown: string[];
  lifecycle_warnings: string[];
  cost_tiers: [number, number][];
}
export interface Build { id: number; project: string; bom: string; variant: string | null; units: number; status: "planned" | "prototype" | "built" | "cancelled"; lines: { sku: string; per_unit: number }[]; created_ms: number; updated_ms: number }
export interface Alternative { sku: string; name: string; available: number; score: number; reasons: string[]; warnings: string[] }
export interface ScrapStat { sku: string; scrapped: number; used_in_builds: number; failure_rate: number; cost: number; causes: [string, number][] }
export interface ExpiryAlert { lot_id: number; sku: string; expires_ms: number; days_left: number; expired: boolean }
export interface Alerts { low: StockRow[]; msl: MslStatus[]; expiring: ExpiryAlert[] }
export interface CountItem { lot_id: number; sku: string; name: string; location: string | null; counted: number | null }
export interface Variance { lot_id: number; sku: string; location: string | null; expected: number; counted: number; variance: number; value: number | null }
export interface AuditReport { audit_id: number; scope: string; counted: number; not_counted: number[]; variances: Variance[]; variance_value: number }
export interface Receipt {
  distributor: string | null;
  distributor_pn: string | null;
  mpn: string | null;
  manufacturer: string | null;
  description: string | null;
  package: string | null;
  quantity: number;
  unit_cost: number | null;
  lot_code: string | null;
  date_code: string | null;
  order_id: string | null;
  customer_ref: string | null;
}
export interface ReceiveReport { received: { sku: string; lot_id: number; quantity: number; created_part: boolean }[]; unmatched: Receipt[] }
export interface Spool { id: number; material: string; brand: string | null; color_name: string | null; color_hex: string | null; diameter_mm: number; initial_g: number; remaining_g: number; tare_g: number | null; nfc_uid: string | null; location: string | null; slot: string | null }
export interface SpoolInput { material: string; brand?: string | null; color_name?: string | null; color_hex?: string | null; diameter_mm?: number | null; initial_g: number; remaining_g?: number | null; tare_g?: number | null; nfc_uid?: string | null; location?: string | null }
export type EventKind = "stock_changed" | "low_stock_alert" | "bom_reserved" | "part_scanned" | "spool_depleted" | "cycle_count_mismatch";
export interface WebhookView { id: number; url: string; events: EventKind[]; enabled: boolean; secret: string }
export interface InvInfo { path: string; scope: "user" | "project"; parts: number; locations: number }

export const invApi = {
  info: () => invoke<InvInfo>("inventory_info"),
  search: (query: string, inStock = false) => invoke<StockRow[]>("inventory_search", { query, inStock }),
  partUpsert: (part: PartInput) => invoke<Part>("inventory_part_upsert", { part }),
  partGet: (sku: string) => invoke<PartDetail>("inventory_part_get", { sku }),
  partDelete: (sku: string) => invoke<void>("inventory_part_delete", { sku }),
  alternatives: (sku: string, need: number) => invoke<Alternative[]>("inventory_alternatives", { sku, need }),
  refs: (text: string) => invoke<({ sku: string; found: false } | { sku: string; found: true; stock: StockRow })[]>("inventory_refs", { text }),
  receive: (lot: LotInput) => invoke<Lot>("inventory_receive", { lot }),
  consume: (sku: string, qty: number, reason: string, force = false) => invoke<void>("inventory_consume", { sku, qty, reason, force }),
  lotSet: (lotId: number, qty: number) => invoke<Lot>("inventory_lot_set", { lotId, qty }),
  lotMove: (lotId: number, qty: number, to: string) => invoke<Lot>("inventory_lot_move", { lotId, qty, to }),
  locations: () => invoke<Location[]>("inventory_locations"),
  locationUpsert: (location: LocationInput) => invoke<Location>("inventory_location_upsert", { location }),
  locationDelete: (path: string) => invoke<void>("inventory_location_delete", { path }),
  bomPlan: (path: string, variant: string | null, units: number) => invoke<{ plan: Plan; variants: string[] }>("inventory_bom_plan", { path, variant, units }),
  buildCreate: (path: string, variant: string | null, units: number) => invoke<Build>("inventory_build_create", { path, variant, units }),
  builds: (all = false) => invoke<Build[]>("inventory_builds", { all }),
  buildPlan: (id: number) => invoke<Plan>("inventory_build_plan", { id }),
  buildReserve: (id: number, allowShort = false) => invoke<Plan>("inventory_build_reserve", { id, allowShort }),
  buildRelease: (id: number) => invoke<void>("inventory_build_release", { id }),
  buildComplete: (id: number, force = false) => invoke<number>("inventory_build_complete", { id, force }),
  buildCancel: (id: number) => invoke<void>("inventory_build_cancel", { id }),
  scrap: (sku: string, qty: number, cause: string, note: string | null, fromStock = true) => invoke<number>("inventory_scrap", { sku, qty, cause, note, fromStock }),
  scrapStats: () => invoke<ScrapStat[]>("inventory_scrap_stats"),
  alerts: () => invoke<Alerts>("inventory_alerts"),
  msl: (lotId: number, action: "open" | "reseal" | "bake", tempC?: number, hours?: number) => invoke<MslStatus>("inventory_msl", { lotId, action, tempC, hours }),
  auditStart: (scope: string) => invoke<[number, CountItem[]]>("inventory_audit_start", { scope }),
  auditCount: (auditId: number, lotId: number, counted: number) => invoke<void>("inventory_audit_count", { auditId, lotId, counted }),
  auditFinish: (auditId: number) => invoke<AuditReport>("inventory_audit_finish", { auditId }),
  ingestParse: (text: string, kind: "csv" | "barcode") => invoke<Receipt[]>("inventory_ingest_parse", { text, kind }),
  ingestCommit: (receipts: Receipt[], location: string | null, createMissing: boolean, scanned: boolean) =>
    invoke<ReceiveReport>("inventory_ingest_commit", { receipts, location, createMissing, scanned }),
  scanLookup: (code: string) => invoke<StockRow | null>("inventory_scan_lookup", { code }),
  calcTape: (lengthMm: number, pkg: string, pitchMm: number | null) => invoke<{ pitch_mm: number; count: number }>("inventory_calc_tape", { lengthMm, package: pkg, pitchMm }),
  calcScale: (sampleG: number, sampleN: number, totalG: number, tareG: number, resolutionG: number) =>
    invoke<{ piece_g: number; count: number; uncertainty: number }>("inventory_calc_scale", { sampleG, sampleN, totalG, tareG, resolutionG }),
  spools: () => invoke<Spool[]>("inventory_spools"),
  spoolAdd: (spool: SpoolInput) => invoke<Spool>("inventory_spool_add", { spool }),
  spoolUpdate: (id: number, action: "deduct" | "weigh" | "slot", grams: number | null, slot: string | null) => invoke<Spool>("inventory_spool_update", { id, action, grams, slot }),
  label: (sku: string, kind: "tape" | "gridfinity", tapeMm: number | null, units: number | null) => invoke<string>("inventory_label", { sku, kind, tapeMm, units }),
  webhooks: () => invoke<WebhookView[]>("inventory_webhooks"),
  webhookAdd: (url: string, secret: string, events: EventKind[]) => invoke<WebhookView>("inventory_webhook_add", { url, secret, events }),
  webhookSet: (id: number, enabled: boolean | null, del = false) => invoke<void>("inventory_webhook_set", { id, enabled, delete: del }),
  webhookTest: (id: number) => invoke<number>("inventory_webhook_test", { id }),
  exportJson: (path: string) => invoke<string>("inventory_export", { path }),
};

/** `1.5`, `12`, `0.0042` without float noise. */
export function qty(n: number): string {
  return Number.isInteger(n) ? n.toLocaleString() : Number(n.toPrecision(6)).toString();
}

export function money(n: number | null | undefined): string {
  return n == null ? "–" : n < 1 ? `$${n.toFixed(4)}` : `$${n.toFixed(2)}`;
}

// ---- Phase 9 integrations (src-tauri/src/invio.rs, invapi.rs)
export interface Offer { source: string; distributor: string; sku: string | null; mpn: string; manufacturer: string | null; description: string | null; stock: number | null; moq: number | null; lead_days: number | null; lifecycle: string; url: string | null; datasheet: string | null; currency: string | null; breaks: [number, number][] }
export interface ErpRow { id: string; sku: string; name: string; quantity: number }
export interface Integrations { refresh_minutes?: Record<string, number>; erp_url: string | null; erp_sites: Record<string, { mapping: Record<string,string>; authenticated: boolean }>; mouser: boolean; nexar: boolean; spoolman_url: string | null; inventree_sites: string[]; inventree_authenticated_sites: string[]; inventree_url: string | null; inventree_token: boolean; wled_host: string | null; api_enabled: boolean; api_port: number; api_lan: boolean; api_token: string | null; api_running: string | null }
export interface Decoded { format: string; text: string }
export interface PurchaseDraft {
  id: string;
  site: string;
  supplier: number;
  lines: { sku: string; supplier_part: number; quantity: number }[];
  status: string;
  detail: string;
}
export const ioApi = {
  purchaseList: () => invoke<PurchaseDraft[]>("inventory_purchase_list"),
  purchaseGenerate: (site: string) => invoke<string[]>("inventory_purchase_generate", { site }),
  purchaseSubmit: (id: string) => invoke<void>("inventory_purchase_submit", { id }),
  purchaseDiscard: (id: string) => invoke<void>("inventory_purchase_discard", { id }),
  integrations: () => invoke<Integrations>("inventory_integrations"),
  setIntegrations: (patch: Record<string, unknown>) => invoke<Integrations>("inventory_integrations_set", { patch }),
  decodeImage: (path: string | null, data: string | null) => invoke<{ codes: Decoded[]; receipts: unknown[] }>("inventory_decode_image", { path, data }),
  sourcing: (sku: string) => invoke<{ offers: Offer[]; errors: string[] }>("inventory_sourcing", { sku }),
  sourcingApply: (sku: string, lifecycle: string | null, datasheet: string | null, unitCost: number | null) => invoke("inventory_sourcing_apply", { sku, lifecycle, datasheet, unitCost }),
  spoolmanImport: () => invoke<{ added: number; updated: number; skipped_archived: number }>("inventory_spoolman_import"),
  erpPreview: (site: string) => invoke<ErpRow[]>("inventory_erp_preview", { site }),
  erpImport: (site: string, rows: ErpRow[]) => refreshing(invoke<number>("inventory_erp_import", { site, rows })),
  inventreePull: (search: string | null, site: string) => refreshing(invoke<{ added: number; linked: number; differences: { sku: string; here: number; inventree: number }[] }>("inventory_inventree_pull", { search, site })),
  inventreePush: (site: string) => invoke<{ pushed: number; skipped: unknown[] }>("inventory_inventree_push", { site }),
  partkeeprImport: (path: string) => refreshing(invoke<{ added: number; already_present: number; skipped: [number, string][] }>("inventory_partkeepr_import", { path })),
  light: (skus: string[], color: string | null) => invoke<{ lit: number; no_led: string[] }>("inventory_light", { skus, color }),
  lightClear: () => invoke<void>("inventory_light_clear"),
  scaleRead: (port: string, baud: number | null, command: string | null) => invoke<{ grams: number; stable: boolean }>("inventory_scale_read", { port, baud, command }),
  nfcRead: () => invoke<{ uid: string; reader: string; spool: unknown }>("inventory_nfc_read"),
  spoolTag: (id: number, uid: string | null) => invoke<Spool>("inventory_spool_tag", { id, uid }),
  label3d: (sku: string, units: number | null) => invoke<string>("inventory_label_3d", { sku, units }),
  apiSet: (enabled: boolean, rotate: boolean) => invoke<Integrations>("inventory_api_set", { enabled, rotate }),
};

/** NFC/RFID tag UIDs come in 4, 7 or 10 bytes (ISO 14443) or 8 bytes (ISO 15693). */
const UID_BYTES = [4, 7, 8, 10];

/** Check a typed tag UID and normalise it the way the backend stores it (upper-case hex, no separators). */
export function parseNfcUid(input: string): { uid: string } | { error: string } {
  const hex = input.trim().replace(/[\s:-]/g, "");
  if (!hex) return { error: "Enter the tag UID (hex, e.g. 04:A1:B2:C3:D4:E5:F6)" };
  if (!/^[0-9a-f]+$/i.test(hex)) return { error: "A tag UID is hex digits (0-9, A-F), optionally separated by : - or spaces" };
  if (hex.length % 2) return { error: "A tag UID has an even number of hex digits (two per byte)" };
  if (!UID_BYTES.includes(hex.length / 2)) return { error: `A tag UID is 4, 7, 8 or 10 bytes; this is ${hex.length / 2} bytes` };
  return { uid: hex.toUpperCase() };
}
