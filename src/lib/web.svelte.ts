// Web search, reader and private downloads (ADR 0027): typed commands, the
// shared download list, and the app-wide magnet-link handler.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type RouteChoice = "direct" | "tor" | "socks" | "interface";
export type Purpose = "search" | "browse" | "download" | "torrent";
export type TorProvider = "auto" | "managed" | "system" | "browser" | "custom";

export interface WebSettings {
  routes: Record<Purpose, RouteChoice>;
  tor_provider: TorProvider;
  tor_custom: string;
  allow_onion: boolean;
  allow_i2p: boolean;
  i2p_proxy: string;
  socks_url: string;
  interface: string;
  leak_check: boolean;
  ip_echo_url: string;
  searx_url: string;
  agents_search: boolean;
  agents_hidden: boolean;
  seed: boolean;
  download_dir: string;
  tor_autostart: boolean;
}

export interface TorStatus {
  installed: boolean;
  running: boolean;
  bootstrap: number;
  last_line: string;
  socks: string | null;
  provider: string;
}

export interface LocalInstance {
  port: number;
  outgoing_proxy: string | null;
  route: string;
}

export interface RouteView {
  choice: RouteChoice;
  ok: boolean;
  label: string;
}

export interface WebStatus {
  tor: TorStatus;
  tor_version: string;
  i2p_up: boolean;
  searx_url: string;
  searx_local: boolean;
  searx_up: boolean | null;
  searx_instance: LocalInstance | null;
  searx_container: string | null;
  docker: boolean;
  vpn_devices: string[];
  direct_device: string | null;
  rqbit: boolean;
  rqbit_version: string;
  routes: Record<Purpose, RouteView>;
  download_dir: string | null;
  log: string[];
}

export interface SearchResult {
  title: string;
  url: string;
  snippet: string;
  engines: string[];
  category: string;
  magnet: string | null;
  seeders: number | null;
  leechers: number | null;
  size: string | null;
  published: string | null;
}

export interface SearchOut {
  query: string;
  results: SearchResult[];
  suggestions: string[];
  answers: string[];
  unresponsive: string[];
  route: string;
  instance: string;
}

export interface PageLink {
  n: number;
  text: string;
  url: string;
}

/** Reader modes (crates/mn-web/src/reader): the same ones the AI tool uses. */
export type ReadMode = "min" | "outline" | "section" | "data" | "query" | "links" | "full";

export interface SectionInfo {
  /** 1-based, as `section_index` takes it. */
  index: number;
  /** 0 for the text before the first heading. */
  level: number;
  title: string;
  tokens: number;
  tokens_with_subsections: number;
}

export interface FetchOut {
  url: string;
  title: string;
  mode: ReadMode;
  kind: "html" | "markdown" | "text" | "json" | "csv" | "feed";
  adapter?: string;
  /** Text for this mode, without the link list. */
  text: string;
  tokens_estimate: number;
  original_bytes: number;
  output_bytes: number;
  reduction: string;
  sections: SectionInfo[];
  /** Links referenced in `text` (in links mode: the list). */
  links: PageLink[];
  truncated: boolean;
  page: number;
  pages: number;
  next?: string;
  route: string;
  content_type: string;
}

export interface ReadOpts {
  mode?: ReadMode;
  section?: string;
  sectionIndex?: number;
  query?: string;
  all?: boolean;
  /** Fetch again instead of using the backend's 10-minute page cache. */
  refresh?: boolean;
}

export interface LeakReport {
  route: string;
  route_ip: string;
  direct_ip: string | null;
  is_tor: boolean | null;
  ok: boolean;
  message: string;
}

export interface Job {
  id: number;
  kind: "http" | "torrent";
  title: string;
  source: string;
  route: string;
  state: "checking" | "installing" | "running" | "seeding" | "done" | "failed" | "cancelled";
  done: number;
  total: number | null;
  mib_per_s: number;
  peers: number | null;
  path: string | null;
  error: string | null;
  notes: string[];
  leak: LeakReport | null;
  detail: string | null;
}

export interface MagnetInfo {
  info_hash: string;
  name: string | null;
  trackers: string[];
  web_seeds: string[];
  size: number | null;
  exact_source: string | null;
  uri: string;
  route: { Ok: string } | { Err: string };
  notes: string[];
  rqbit: boolean;
  seed: boolean;
  tor: boolean;
  has_file: boolean;
}

export const webApi = {
  settings: () => invoke<WebSettings>("web_settings_get"),
  setSettings: (settings: WebSettings) => invoke<WebSettings>("web_settings_set", { settings }),
  status: () => invoke<WebStatus>("web_status"),
  search: (query: string, category: string, page: number) => invoke<SearchOut>("web_search", { query, category, page, language: navigator.language || "auto" }),
  fetch: (url: string, o: ReadOpts = {}) => invoke<FetchOut>("web_fetch", { url, mode: o.mode, section: o.section, sectionIndex: o.sectionIndex, query: o.query, all: o.all, refresh: o.refresh }),
  savePage: (title: string, url: string, text: string) => invoke<string>("web_save_page", { title, url, text }),
  leakCheck: (purpose: Purpose) => invoke<LeakReport>("web_leak_check", { purpose }),
  torInstall: () => invoke<string>("web_tor_install"),
  torStart: () => invoke<void>("web_tor_start"),
  torStop: () => invoke<void>("web_tor_stop"),
  rqbitInstall: () => invoke<string>("web_rqbit_install"),
  searxStart: () => invoke<LocalInstance>("web_searx_local_start"),
  searxStop: () => invoke<void>("web_searx_local_stop"),
  jobs: () => invoke<Job[]>("web_jobs"),
  cancel: (id: number) => invoke<void>("web_job_cancel", { id }),
  clearJobs: () => invoke<void>("web_jobs_clear"),
  download: (url: string) => invoke<number>("web_download", { url }),
  magnetInfo: (uri: string) => invoke<MagnetInfo>("web_magnet_info", { uri }),
  torrent: (uri: string, seed?: boolean) => invoke<number>("web_torrent_start", { uri, seed }),
  openExternal: (uri: string) => invoke<void>("web_open_external", { uri }),
};

/** Shared state: the download list (kept in step by `web:job`) and a magnet waiting for the Web column. */
export const web = $state<{ jobs: Job[]; pendingMagnet: string | null; pendingUrl: string | null }>({ jobs: [], pendingMagnet: null, pendingUrl: null });

export function upsertJob(list: Job[], j: Job): Job[] {
  const i = list.findIndex((x) => x.id === j.id);
  if (i < 0) return [...list, j];
  const out = list.slice();
  out[i] = j;
  return out;
}

export function isLive(j: Job): boolean {
  return j.state === "checking" || j.state === "installing" || j.state === "running" || j.state === "seeding";
}

/** A link to a `.torrent` file (opened in the torrent dialog, not the reader). */
export function isTorrentUrl(raw: string): boolean {
  return /^https?:\/\/\S+\.torrent([?#]\S*)?$/i.test(raw.trim());
}

/** What the search box holds: a magnet or .torrent link, a web address, or a query. */
export function classifyInput(raw: string): "magnet" | "url" | "query" {
  const t = raw.trim();
  if (/^magnet:\?/i.test(t) || isTorrentUrl(t)) return "magnet";
  if (/^https?:\/\/\S+$/i.test(t)) return "url";
  // A bare host with a dot and no spaces: example.com/x, something.onion, stats.i2p
  if (!/\s/.test(t) && /^[a-z0-9-]+(\.[a-z0-9-]+)+(:\d+)?(\/\S*)?$/i.test(t)) return "url";
  return "query";
}

export function humanBytes(n: number | null | undefined): string {
  if (n == null) return "?";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let f = n;
  let i = 0;
  while (f >= 1024 && i < u.length - 1) {
    f /= 1024;
    i++;
  }
  return i === 0 ? `${n} B` : `${f.toFixed(1)} ${u[i]}`;
}

/** A page's text as Markdown, with its numbered links listed at the end. */
export function pageMarkdown(p: FetchOut): string {
  const links = p.mode === "links" || !p.links.length ? "" : `\n\nLinks:\n${p.links.map((l) => `[${l.n}] ${l.url}`).join("\n")}`;
  return `${p.text}${links}`;
}

/** Split reader text into text runs and `[n]` link references. */
export function splitRefs(text: string): ({ t: string } | { n: number })[] {
  const out: ({ t: string } | { n: number })[] = [];
  const re = /\[(\d+)\]/g;
  let last = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m.index > last) out.push({ t: text.slice(last, m.index) });
    out.push({ n: Number(m[1]) });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push({ t: text.slice(last) });
  return out;
}

let started = false;

/**
 * Keep `web.jobs` in step with the backend, and send every `magnet:` link
 * clicked anywhere in the app to the Web column instead of the webview.
 */
export function startWeb(open: () => void): () => void {
  if (started) return () => undefined;
  started = true;
  void webApi
    .jobs()
    .then((j) => (web.jobs = j))
    .catch(() => undefined);
  const un = listen<Job>("web:job", (e) => (web.jobs = upsertJob(web.jobs, e.payload)));
  const onClick = (ev: MouseEvent) => {
    const a = (ev.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
    const href = a?.getAttribute("href") ?? "";
    if (!/^magnet:\?/i.test(href)) return;
    ev.preventDefault();
    ev.stopPropagation();
    web.pendingMagnet = href;
    open();
  };
  document.addEventListener("click", onClick, true);
  return () => {
    started = false;
    document.removeEventListener("click", onClick, true);
    void un.then((f) => f());
  };
}
