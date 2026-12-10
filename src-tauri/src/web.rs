//! Web search, hidden services and private downloads (ADR 0027): state,
//! commands, `web:job` / `web:log` events and the opt-in agent tools.
//!
//! Every request picks its route from the settings (direct, Tor, SOCKS, VPN
//! device). A route that is not up is an error, never a reason to go direct.

use super::{err, AppState, CmdResult};
use mn_mcp::tool::{Safety, ToolError, ToolSpec};
use mn_web::leak::{self, LeakReport};
use mn_web::route::{self, Purpose, Resolved, RouteChoice, WebSettings};
use mn_web::searx::{self, LocalInstance};
use mn_web::{bencode, download, magnet, reader, tor, torrent};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use url::Url;

const LEAK_TTL: Duration = Duration::from_secs(600);
const PAGE_MAX: usize = 5 * 1024 * 1024;
/// Fetched pages are kept briefly so switching reader modes, or an agent's
/// outline-then-section, does not fetch again (over Tor that is slow).
const PAGE_TTL: Duration = Duration::from_secs(600);
const PAGE_CACHE: usize = 6;
const LOG_CAP: usize = 200;

/// One download (HTTP file or torrent), as the Web column shows it.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Job {
    pub id: u64,
    /// `http` or `torrent`.
    pub kind: String,
    pub title: String,
    pub source: String,
    pub route: String,
    /// checking | installing | running | seeding | done | failed | cancelled
    pub state: String,
    pub done: u64,
    pub total: Option<u64>,
    pub mib_per_s: f64,
    pub peers: Option<u64>,
    /// Project-relative path of the result.
    pub path: Option<String>,
    pub error: Option<String>,
    pub notes: Vec<String>,
    pub leak: Option<LeakReport>,
    /// What it is doing right now ("getting metadata from peers…").
    pub detail: Option<String>,
}

impl Job {
    fn live(&self) -> bool {
        matches!(self.state.as_str(), "checking" | "installing" | "running" | "seeding")
    }
}

pub struct WebState {
    /// `<app data>/web`
    pub dir: PathBuf,
    settings: Mutex<WebSettings>,
    pub tor: tor::ManagedTor,
    jobs: Mutex<Vec<Job>>,
    cancels: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    children: Mutex<HashMap<u64, Child>>,
    next: AtomicU64,
    leaks: Mutex<HashMap<String, (Instant, LeakReport)>>,
    log: Mutex<VecDeque<String>>,
    pages: Mutex<VecDeque<CachedPage>>,
}

/// A fetched response body, kept for [`PAGE_TTL`]. Agents and the user have
/// separate entries (agents see hidden services only with their own switch).
#[derive(Clone)]
struct CachedPage {
    agent: bool,
    /// The address asked for and the final one after redirects.
    keys: Vec<String>,
    url: Url,
    content_type: String,
    body: Arc<String>,
    route: String,
    at: Instant,
}

impl WebState {
    pub fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join("web");
        let settings = std::fs::read_to_string(dir.join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Self {
            dir,
            settings: Mutex::new(settings),
            tor: tor::ManagedTor::default(),
            jobs: Mutex::default(),
            cancels: Mutex::default(),
            children: Mutex::default(),
            next: AtomicU64::new(1),
            leaks: Mutex::default(),
            log: Mutex::default(),
            pages: Mutex::default(),
        }
    }

    fn cached_page(&self, agent: bool, url: &str) -> Option<CachedPage> {
        let mut g = self.pages.lock().unwrap();
        g.retain(|p| p.at.elapsed() < PAGE_TTL);
        g.iter().find(|p| p.agent == agent && p.keys.iter().any(|k| k == url)).cloned()
    }

    fn cache_page(&self, page: CachedPage) {
        let mut g = self.pages.lock().unwrap();
        g.retain(|p| !(p.agent == page.agent && p.keys.iter().any(|k| page.keys.contains(k))));
        g.push_front(page);
        g.truncate(PAGE_CACHE);
    }

    pub fn settings(&self) -> WebSettings {
        self.settings.lock().unwrap().clone()
    }

    fn save(&self, s: &WebSettings) -> CmdResult<()> {
        std::fs::create_dir_all(&self.dir).map_err(err)?;
        let tmp = self.dir.join("settings.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(s).map_err(err)?).map_err(err)?;
        std::fs::rename(&tmp, self.dir.join("settings.json")).map_err(err)?;
        *self.settings.lock().unwrap() = s.clone();
        // Routes or hidden-service rules may have changed: nothing fetched under the old ones is reused.
        self.pages.lock().unwrap().clear();
        Ok(())
    }

    /// The live Tor SOCKS address (None: no Tor) and who provides it.
    pub fn tor_socks(&self) -> (Option<String>, String) {
        tor::socks_for(&self.settings(), &self.tor)
    }

    fn log(&self, app: &AppHandle, line: impl Into<String>) {
        let line = line.into();
        let mut g = self.log.lock().unwrap();
        g.push_back(line.clone());
        while g.len() > LOG_CAP {
            g.pop_front();
        }
        let _ = app.emit("web:log", line);
    }

    fn add_job(&self, app: &AppHandle, mut job: Job) -> u64 {
        job.id = self.next.fetch_add(1, Ordering::SeqCst);
        let id = job.id;
        self.jobs.lock().unwrap().push(job.clone());
        let _ = app.emit("web:job", job);
        id
    }

    fn update(&self, app: &AppHandle, id: u64, f: impl FnOnce(&mut Job)) {
        let job = {
            let mut g = self.jobs.lock().unwrap();
            let Some(j) = g.iter_mut().find(|j| j.id == id) else { return };
            f(j);
            j.clone()
        };
        let _ = app.emit("web:job", job);
    }

    fn fail(&self, app: &AppHandle, id: u64, e: impl Into<String>) {
        let e = e.into();
        self.update(app, id, |j| {
            j.state = "failed".into();
            j.error = Some(e);
            j.mib_per_s = 0.0;
            j.detail = None;
        });
    }

    /// The leak check before a download on a non-direct route (cached for 10 minutes).
    async fn ensure_no_leak(&self, r: &Resolved, tor_route: bool, s: &WebSettings) -> Result<Option<LeakReport>, String> {
        if !s.leak_check || *r == Resolved::Direct || matches!(r, Resolved::HttpProxy(_)) {
            return Ok(None);
        }
        let key = format!("{}|{tor_route}", r.label());
        if let Some((t, rep)) = self.leaks.lock().unwrap().get(&key) {
            if t.elapsed() < LEAK_TTL && rep.ok {
                return Ok(Some(rep.clone()));
            }
        }
        let rep = leak::check(r, tor_route, &s.ip_echo_url).await;
        self.leaks.lock().unwrap().insert(key, (Instant::now(), rep.clone()));
        if rep.ok {
            Ok(Some(rep))
        } else {
            Err(format!("leak check failed, nothing was downloaded: {}", rep.message))
        }
    }

    /// Start the app's Tor at launch when the user asked for it.
pub fn autostart(app: &AppHandle) {
    let st = app.state::<WebState>();
    let s = st.settings();
    let wanted = s.routes.search == RouteChoice::Tor || s.routes.browse == RouteChoice::Tor || s.routes.download == RouteChoice::Tor || s.routes.torrent == RouteChoice::Tor || s.allow_onion;
    if s.tor_autostart && wanted && tor::installed(&st.dir) && matches!(s.tor_provider, route::TorProvider::Auto | route::TorProvider::Managed) && st.tor.start(&st.dir).is_ok() {
        st.log(app, "started Tor at launch");
    }
}

/// Stop everything this module started (app exit).
    pub fn on_exit(&self) {
        for c in self.cancels.lock().unwrap().values() {
            c.store(true, Ordering::SeqCst);
        }
        for (_, mut ch) in self.children.lock().unwrap().drain() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        self.tor.stop();
    }
}

// ------------------------------------------------------------------ helpers

fn parse_url(raw: &str) -> CmdResult<Url> {
    let t = raw.trim();
    // Hidden services are already end-to-end encrypted and usually serve plain http.
    let host = t.split(['/', ':']).next().unwrap_or_default().to_ascii_lowercase();
    let scheme = if route::is_onion(&host) || route::is_i2p(&host) { "http" } else { "https" };
    let with_scheme = if t.contains("://") { t.to_string() } else { format!("{scheme}://{t}") };
    Url::parse(&with_scheme).map_err(|e| format!("'{t}' is not a web address: {e}"))
}

fn is_loopback_url(u: &Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Settings as an agent sees them: hidden services only with their own switch.
fn agent_view(mut s: WebSettings) -> WebSettings {
    if !s.agents_hidden {
        s.allow_onion = false;
        s.allow_i2p = false;
    }
    s
}

/// A per-hop client factory: every redirect is resolved and checked again.
fn resolver(s: WebSettings, socks: Option<String>, purpose: Purpose, timeout: Duration) -> impl Fn(&Url) -> Result<reqwest::Client, String> {
    move |u: &Url| {
        let r = route::resolve(&s, purpose, u, socks.as_deref())?;
        route::check(&r)?;
        let t = if r == Resolved::Direct { timeout } else { timeout.max(Duration::from_secs(60)) };
        route::client(&r, t)
    }
}

/// `<project>/<download_dir>`, refusing anything outside the project.
fn out_dir(app: &AppHandle, s: &WebSettings) -> CmdResult<(PathBuf, PathBuf)> {
    let root = app.state::<AppState>().root()?;
    let raw = s.download_dir.trim();
    let rel = Path::new(if raw.is_empty() { "downloads" } else { raw });
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err("the download folder must be a folder inside the project (like downloads)".into());
    }
    Ok((root.join(rel), root))
}

fn rel_to(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).display().to_string()
}

fn instance_file(st: &WebState) -> PathBuf {
    st.dir.join("searxng").join("instance.json")
}

fn read_instance(st: &WebState) -> Option<LocalInstance> {
    std::fs::read_to_string(instance_file(st)).ok().and_then(|s| serde_json::from_str(&s).ok())
}

/// The proxy a local SearXNG must use for the search route: (proxy, label, is Tor).
fn search_proxy(s: &WebSettings, socks: Option<&str>) -> CmdResult<(Option<String>, String, bool)> {
    match s.routes.search {
        RouteChoice::Direct => Ok((None, "direct".into(), false)),
        RouteChoice::Tor => {
            let a = socks.ok_or("Tor is not running: start it in the Web settings (no root needed)")?;
            Ok((Some(route::socks_url(a)?), "Tor".into(), true))
        }
        RouteChoice::Socks => {
            let u = route::socks_url(&s.socks_url)?;
            let label = Resolved::Socks(u.clone()).label();
            Ok((Some(u), label, false))
        }
        RouteChoice::Interface => Err("a local SearXNG runs in a container, which can't be bound to a VPN device: use Tor or a SOCKS proxy for search, or a remote instance".into()),
    }
}

/// `docker ps` for the local instance: None when Docker is unusable.
fn docker_container_status() -> Option<String> {
    let out = Command::new("docker")
        .args(["ps", "--filter", &format!("name=^{}$", searx::LOCAL_CONTAINER), "--format", "{{.Status}}"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn free_port() -> CmdResult<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(err)?;
    Ok(l.local_addr().map_err(err)?.port())
}

fn tail(path: &Path, n: usize) -> String {
    let s = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// MiB/s from successive byte counts.
struct Speed(Mutex<(Instant, u64, f64)>);

impl Speed {
    fn new(start: u64) -> Self {
        Self(Mutex::new((Instant::now(), start, 0.0)))
    }
    fn tick(&self, done: u64) -> f64 {
        let mut g = self.0.lock().unwrap();
        let dt = g.0.elapsed().as_secs_f64();
        if dt >= 0.5 {
            let inst = done.saturating_sub(g.1) as f64 / dt / 1_048_576.0;
            g.2 = if g.2 == 0.0 { inst } else { g.2 * 0.6 + inst * 0.4 };
            *g = (Instant::now(), done, g.2);
        }
        g.2
    }
}

// ------------------------------------------------------------------ search and reader

#[derive(Debug, Clone, Serialize)]
pub struct SearchOut {
    #[serde(flatten)]
    pub page: searx::SearchPage,
    pub route: String,
    pub instance: String,
}

async fn search(app: &AppHandle, q: &str, category: &str, pageno: u32, language: &str, agent: bool) -> CmdResult<SearchOut> {
    if q.trim().is_empty() {
        return Err("type something to search for".into());
    }
    let st = app.state::<WebState>();
    let s = if agent { agent_view(st.settings()) } else { st.settings() };
    let (socks, _) = st.tor_socks();
    let base = parse_url(&s.searx_url)?;
    let url = searx::search_url(base.as_str(), q.trim(), category, pageno, 0, language)?;
    let (client, label) = if is_loopback_url(&base) {
        // A local instance: the route applies to the instance's own outgoing searches.
        let inst = read_instance(&st);
        let label = match s.routes.search {
            RouteChoice::Direct => format!("local SearXNG → {}", inst.as_ref().map(|i| i.route.as_str()).unwrap_or("direct")),
            _ => {
                let (want, label, _) = search_proxy(&s, socks.as_deref())?;
                match &inst {
                    Some(i) if i.outgoing_proxy == want => format!("local SearXNG → {label}"),
                    Some(i) => return Err(format!("the local SearXNG sends searches {} but the search route is {label}: restart it from the Web settings (nothing was sent)", i.route)),
                    None => return Err("this local SearXNG wasn't started by the app, so the app can't promise where it sends your searches (nothing was sent). Start the app's local SearXNG in the Web settings, or set the search route to direct".into()),
                }
            }
        };
        (route::client(&Resolved::Direct, Duration::from_secs(40)).map_err(err)?, label)
    } else {
        let r = route::resolve(&s, Purpose::Search, &url, socks.as_deref())?;
        route::check(&r)?;
        (route::client(&r, Duration::from_secs(45))?, r.label())
    };
    let mut req = client.get(url.clone());
    if is_loopback_url(&base) {
        // SearXNG's bot detection expects a proxy header; this request never leaves the machine.
        req = req.header("X-Real-IP", "127.0.0.1");
    }
    let resp = req.send().await.map_err(|e| {
        if is_loopback_url(&base) && e.is_connect() {
            "the local SearXNG isn't running: start it in the Web settings".to_string()
        } else {
            format!("search failed: {}", mn_web::download::error_chain(&e))
        }
    })?;
    if !resp.status().is_success() {
        return Err(searx::status_message(resp.status().as_u16()));
    }
    let body = resp.text().await.map_err(err)?;
    let page = searx::parse(q.trim(), &body)?;
    Ok(SearchOut { page, route: label, instance: base.to_string() })
}

#[derive(Debug, Clone, Serialize)]
pub struct FetchOut {
    #[serde(flatten)]
    pub page: reader::ReadResult,
    pub route: String,
    pub content_type: String,
}

/// The body of a page: from the short-lived cache unless `refresh`, else
/// fetched over the browse route. For GitHub repo and file pages the raw file
/// (README.md, the blob) is tried first: much smaller, and already text.
async fn fetch_body(app: &AppHandle, raw: &str, agent: bool, refresh: bool) -> CmdResult<CachedPage> {
    let st = app.state::<WebState>();
    let url = parse_url(raw)?;
    if !refresh {
        if let Some(hit) = st.cached_page(agent, url.as_str()) {
            return Ok(hit);
        }
    }
    let s = if agent { agent_view(st.settings()) } else { st.settings() };
    let (socks, _) = st.tor_socks();
    let first = route::resolve(&s, Purpose::Browse, &url, socks.as_deref())?;
    let resolve = resolver(s.clone(), socks, Purpose::Browse, Duration::from_secs(30));
    let mut got = None;
    if let Some(raw_url) = reader::adapters::raw_source(&url) {
        // Same route and rules (the resolver checks every hop); any failure falls back to the page.
        if let Ok((u, ct, body)) = download::fetch_text(&raw_url, &resolve, PAGE_MAX).await {
            if !body.trim().is_empty() && !ct.to_ascii_lowercase().contains("html") {
                got = Some((u, ct, body));
            }
        }
    }
    let (final_url, ctype, body) = match got {
        Some(g) => g,
        None => download::fetch_text(&url, &resolve, PAGE_MAX).await?,
    };
    let kind = reader::passthrough::detect(&ctype, &final_url, &body);
    let lower = ctype.to_ascii_lowercase();
    let text_like = lower.is_empty() || lower.starts_with("text/") || lower.contains("json") || lower.contains("xml") || lower.contains("csv") || kind == reader::Kind::Html;
    if !text_like {
        return Err(format!("{ctype} is not a page: download it instead"));
    }
    let page = CachedPage { agent, keys: vec![url.to_string(), final_url.to_string()], url: final_url, content_type: ctype, body: Arc::new(body), route: first.label(), at: Instant::now() };
    st.cache_page(page.clone());
    Ok(page)
}

async fn fetch(app: &AppHandle, raw: &str, agent: bool, refresh: bool, opts: &reader::ReadOptions) -> CmdResult<FetchOut> {
    let p = fetch_body(app, raw, agent, refresh).await?;
    let page = reader::read_page(&p.body, &p.content_type, &p.url, opts);
    Ok(FetchOut { page, route: p.route, content_type: p.content_type })
}

#[tauri::command]
pub async fn web_search(app: AppHandle, query: String, category: Option<String>, page: Option<u32>, language: Option<String>) -> CmdResult<SearchOut> {
    search(&app, &query, category.as_deref().unwrap_or("general"), page.unwrap_or(1), language.as_deref().unwrap_or("auto"), false).await
}

/// Read a page in one of the reader modes. Without `max_chars` the whole
/// text comes back (the Web column pages it itself); `refresh` skips the cache.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn web_fetch(app: AppHandle, url: String, mode: Option<String>, section: Option<String>, section_index: Option<usize>, query: Option<String>, page: Option<usize>, max_chars: Option<usize>, all: Option<bool>, refresh: Option<bool>) -> CmdResult<FetchOut> {
    let mode = match mode.as_deref() {
        None => reader::ReadMode::Min,
        Some(m) => reader::ReadMode::parse(m).ok_or_else(|| format!("unknown reader mode '{m}'"))?,
    };
    let opts = reader::ReadOptions { mode, section, section_index, query, page: page.unwrap_or(1), max_chars: Some(max_chars.unwrap_or(2_000_000)), all: all.unwrap_or(false) };
    fetch(&app, &url, false, refresh.unwrap_or(false), &opts).await
}

/// Save the reader's text into the project as Markdown; returns the project-relative path.
#[tauri::command]
pub fn web_save_page(app: AppHandle, title: String, url: String, text: String) -> CmdResult<String> {
    let st = app.state::<WebState>();
    let (dir, root) = out_dir(&app, &st.settings())?;
    let dir = dir.join("pages");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let slug: String = title.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).take(10).collect::<Vec<_>>().join("-");
    let slug = if slug.is_empty() { "page".to_string() } else { slug };
    let mut path = dir.join(format!("{slug}.md"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{slug}-{n}.md"));
        n += 1;
    }
    std::fs::write(&path, format!("# {}\n\nSource: <{url}>\n\n{text}\n", title.trim())).map_err(err)?;
    Ok(rel_to(&root, &path))
}

// ------------------------------------------------------------------ settings and status

#[tauri::command]
pub fn web_settings_get(app: AppHandle) -> WebSettings {
    app.state::<WebState>().settings()
}

#[tauri::command]
pub fn web_settings_set(app: AppHandle, settings: WebSettings) -> CmdResult<WebSettings> {
    let mut s = settings;
    if !s.socks_url.trim().is_empty() {
        s.socks_url = route::socks_url(&s.socks_url)?;
    }
    let d = s.download_dir.trim().to_string();
    if Path::new(&d).is_absolute() || Path::new(&d).components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err("the download folder must be a folder inside the project (like downloads)".into());
    }
    s.download_dir = if d.is_empty() { "downloads".into() } else { d };
    parse_url(&s.searx_url)?;
    let st = app.state::<WebState>();
    st.save(&s)?;
    st.leaks.lock().unwrap().clear();
    register_tools(&app);
    Ok(s)
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteView {
    pub choice: RouteChoice,
    pub ok: bool,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebStatus {
    pub tor: tor::TorStatus,
    pub tor_version: &'static str,
    pub i2p_up: bool,
    pub searx_url: String,
    pub searx_local: bool,
    pub searx_up: Option<bool>,
    pub searx_instance: Option<LocalInstance>,
    pub searx_container: Option<String>,
    pub docker: bool,
    pub vpn_devices: Vec<String>,
    pub direct_device: Option<String>,
    pub rqbit: bool,
    pub rqbit_version: &'static str,
    pub routes: BTreeMap<String, RouteView>,
    pub download_dir: Option<String>,
    pub log: Vec<String>,
}

#[tauri::command]
pub async fn web_status(app: AppHandle) -> CmdResult<WebStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<WebState>();
        let s = st.settings();
        let (socks, provider) = st.tor_socks();
        let (bootstrap, last_line) = st.tor.bootstrap();
        let tor = tor::TorStatus { installed: tor::installed(&st.dir), running: st.tor.running(), bootstrap, last_line, socks: socks.clone(), provider };
        let probe = Url::parse("https://example.com/").unwrap();
        let mut routes = BTreeMap::new();
        for (name, p) in [("search", Purpose::Search), ("browse", Purpose::Browse), ("download", Purpose::Download), ("torrent", Purpose::Torrent)] {
            let v = match route::resolve(&s, p, &probe, socks.as_deref()).and_then(|r| route::check(&r).map(|_| r)) {
                Ok(r) => RouteView { choice: s.routes.get(p), ok: true, label: r.label() },
                Err(e) => RouteView { choice: s.routes.get(p), ok: false, label: e },
            };
            routes.insert(name.to_string(), v);
        }
        let base = parse_url(&s.searx_url).ok();
        let local = base.as_ref().is_some_and(is_loopback_url);
        let searx_up = base.as_ref().filter(|_| local).map(|b| route::proxy_up(&format!("{}:{}", b.host_str().unwrap_or("127.0.0.1"), b.port_or_known_default().unwrap_or(80))));
        let container = docker_container_status();
        let download_dir = out_dir(&app, &s).ok().map(|(d, r)| rel_to(&r, &d));
        let log: Vec<String> = st.log.lock().unwrap().iter().cloned().collect();
        WebStatus {
            tor,
            tor_version: tor::TOR_VERSION,
            i2p_up: route::proxy_up(&s.i2p_proxy),
            searx_url: s.searx_url.clone(),
            searx_local: local,
            searx_up,
            searx_instance: read_instance(&st),
            docker: container.is_some(),
            searx_container: container.filter(|c| !c.is_empty()),
            vpn_devices: route::vpn_devices(),
            direct_device: route::direct_device(),
            rqbit: torrent::binary(&st.dir).is_file(),
            rqbit_version: torrent::RQBIT_VERSION,
            routes,
            download_dir,
            log,
        }
    })
    .await
    .map_err(err)
}

/// Run the leak check for a purpose's route now (not cached).
#[tauri::command]
pub async fn web_leak_check(app: AppHandle, purpose: Purpose) -> CmdResult<LeakReport> {
    let st = app.state::<WebState>();
    let s = st.settings();
    let (socks, _) = st.tor_socks();
    let probe = Url::parse("https://example.com/").unwrap();
    let r = route::resolve(&s, purpose, &probe, socks.as_deref())?;
    route::check(&r)?;
    let tor_route = s.routes.get(purpose) == RouteChoice::Tor;
    let rep = leak::check(&r, tor_route, &s.ip_echo_url).await;
    st.leaks.lock().unwrap().insert(format!("{}|{tor_route}", r.label()), (Instant::now(), rep.clone()));
    Ok(rep)
}

// ------------------------------------------------------------------ Tor, rqbit and the local SearXNG

#[tauri::command]
pub async fn web_tor_install(app: AppHandle) -> CmdResult<String> {
    let st = app.state::<WebState>();
    let dir = st.dir.clone();
    let a = app.clone();
    let log = move |l: String| a.state::<WebState>().log(&a, l);
    let path = tor::install(&dir, &log).await?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn web_tor_start(app: AppHandle) -> CmdResult<()> {
    let st = app.state::<WebState>();
    st.tor.start(&st.dir)?;
    st.log(&app, format!("started Tor {} (SOCKS {})", tor::TOR_VERSION, tor::MANAGED_SOCKS));
    Ok(())
}

#[tauri::command]
pub fn web_tor_stop(app: AppHandle) {
    let st = app.state::<WebState>();
    st.tor.stop();
    st.log(&app, "stopped Tor");
}

#[tauri::command]
pub async fn web_rqbit_install(app: AppHandle) -> CmdResult<String> {
    let st = app.state::<WebState>();
    st.log(&app, format!("downloading rqbit {} from GitHub", torrent::RQBIT_VERSION));
    let p = torrent::install(&st.dir).await?;
    st.log(&app, format!("verified and installed {}", p.display()));
    Ok(p.display().to_string())
}

/// Start the app's SearXNG container on 127.0.0.1, sending searches the search route's way.
#[tauri::command]
pub async fn web_searx_local_start(app: AppHandle) -> CmdResult<LocalInstance> {
    let st = app.state::<WebState>();
    let mut s = st.settings();
    let (socks, _) = st.tor_socks();
    let (proxy, label, is_tor) = search_proxy(&s, socks.as_deref())?;
    let base = parse_url(&s.searx_url)?;
    let port = if is_loopback_url(&base) { base.port_or_known_default().unwrap_or(8888) } else { 8888 };
    let host_net = proxy.as_deref().is_some_and(searx::proxy_is_loopback);
    let cfg = st.dir.join("searxng");
    std::fs::create_dir_all(&cfg).map_err(err)?;
    let secret: String = {
        use rand::Rng;
        let b: [u8; 32] = rand::thread_rng().gen();
        b.iter().map(|x| format!("{x:02x}")).collect()
    };
    std::fs::write(cfg.join("settings.yml"), searx::local_settings_yaml(&secret, proxy.as_deref(), is_tor)).map_err(err)?;
    let args = searx::docker_run_args(&cfg.display().to_string(), port, host_net);
    st.log(&app, format!("starting local SearXNG on 127.0.0.1:{port}, searches go {label} (the first start downloads the image)"));
    let a2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<()> {
        let _ = Command::new("docker").args(["rm", "-f", searx::LOCAL_CONTAINER]).stdin(Stdio::null()).output();
        let mut probe = std::net::TcpListener::bind(("127.0.0.1", port)).map(|_| ()).map_err(|_| format!("port {port} is already in use on 127.0.0.1: change the SearXNG address in the Web settings"));
        if probe.is_err() && docker_container_status().is_some_and(|c| c.is_empty()) {
            // A just-removed container can hold the port for a moment.
            std::thread::sleep(Duration::from_millis(800));
            probe = std::net::TcpListener::bind(("127.0.0.1", port)).map(|_| ()).map_err(|_| format!("port {port} is already in use on 127.0.0.1: change the SearXNG address in the Web settings"));
        }
        probe?;
        let out = Command::new("docker").args(&args).stdin(Stdio::null()).output().map_err(|e| format!("docker: {e}"))?;
        if !out.status.success() {
            return Err(format!("docker run failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        a2.state::<WebState>().log(&a2, "container started, waiting for SearXNG to answer");
        Ok(())
    })
    .await
    .map_err(err)??;
    let inst = LocalInstance { port, outgoing_proxy: proxy, route: label };
    std::fs::write(instance_file(&st), serde_json::to_vec_pretty(&inst).map_err(err)?).map_err(err)?;
    let want = format!("http://127.0.0.1:{port}");
    if s.searx_url.trim_end_matches('/') != want {
        s.searx_url = want.clone();
        st.save(&s)?;
    }
    let c = route::client(&Resolved::Direct, Duration::from_secs(3))?;
    for _ in 0..60 {
        if c.get(format!("{want}/healthz")).send().await.is_ok_and(|r| r.status().is_success()) {
            st.log(&app, format!("local SearXNG is up at {want}"));
            return Ok(inst);
        }
        if docker_container_status().is_some_and(|c| c.is_empty()) {
            let logs = Command::new("docker").args(["logs", "--tail", "15", searx::LOCAL_CONTAINER]).output().map(|o| String::from_utf8_lossy(&o.stderr).to_string() + &String::from_utf8_lossy(&o.stdout)).unwrap_or_default();
            return Err(format!("the SearXNG container stopped: {}", logs.trim()));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err("SearXNG did not answer within a minute: see `docker logs mn-searxng`".into())
}

#[tauri::command]
pub async fn web_searx_local_stop(app: AppHandle) -> CmdResult<()> {
    let st = app.state::<WebState>();
    let _ = std::fs::remove_file(instance_file(&st));
    tauri::async_runtime::spawn_blocking(|| Command::new("docker").args(["stop", "-t", "3", searx::LOCAL_CONTAINER]).stdin(Stdio::null()).output()).await.map_err(err)?.map_err(err)?;
    st.log(&app, "stopped local SearXNG");
    Ok(())
}

// ------------------------------------------------------------------ downloads

#[tauri::command]
pub fn web_jobs(app: AppHandle) -> Vec<Job> {
    app.state::<WebState>().jobs.lock().unwrap().clone()
}

#[tauri::command]
pub fn web_job_cancel(app: AppHandle, id: u64) {
    let st = app.state::<WebState>();
    if let Some(c) = st.cancels.lock().unwrap().get(&id) {
        c.store(true, Ordering::SeqCst);
    }
    let child = st.children.lock().unwrap().remove(&id);
    if let Some(mut ch) = child {
        let _ = ch.kill();
        let _ = ch.wait();
    }
}

#[tauri::command]
pub fn web_jobs_clear(app: AppHandle) {
    app.state::<WebState>().jobs.lock().unwrap().retain(Job::live);
}

/// Download a file into the project through the download route.
#[tauri::command]
pub async fn web_download(app: AppHandle, url: String) -> CmdResult<u64> {
    let st = app.state::<WebState>();
    let s = st.settings();
    let url = parse_url(&url)?;
    let (out, root) = out_dir(&app, &s)?;
    let (socks, _) = st.tor_socks();
    let r = route::resolve(&s, Purpose::Download, &url, socks.as_deref())?;
    route::check(&r)?;
    let tor_route = s.routes.download == RouteChoice::Tor || route::is_onion(url.host_str().unwrap_or_default());
    let title = url.path_segments().and_then(|mut p| p.next_back().map(str::to_string)).filter(|t| !t.is_empty()).unwrap_or_else(|| url.host_str().unwrap_or("download").to_string());
    let id = st.add_job(&app, Job { kind: "http".into(), title, source: url.to_string(), route: r.label(), state: "checking".into(), ..Default::default() });
    let cancel = Arc::new(AtomicBool::new(false));
    st.cancels.lock().unwrap().insert(id, cancel.clone());
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app2.state::<WebState>();
        match st.ensure_no_leak(&r, tor_route, &s).await {
            Ok(rep) => st.update(&app2, id, |j| {
                j.leak = rep;
                j.state = "running".into();
            }),
            Err(e) => {
                st.fail(&app2, id, e);
                st.cancels.lock().unwrap().remove(&id);
                return;
            }
        }
        let resolve = resolver(s.clone(), socks, Purpose::Download, Duration::from_secs(24 * 3600));
        let speed = Speed::new(0);
        let res = download::download(&url, &out, &resolve, &cancel, |p| {
            let v = speed.tick(p.done);
            st.update(&app2, id, |j| {
                j.title = p.file.clone();
                j.done = p.done;
                j.total = p.total;
                j.mib_per_s = v;
            })
        })
        .await;
        match res {
            Ok(path) => st.update(&app2, id, |j| {
                j.state = "done".into();
                j.mib_per_s = 0.0;
                j.path = Some(rel_to(&root, &path));
            }),
            Err(_) if cancel.load(Ordering::SeqCst) => st.update(&app2, id, |j| {
                j.state = "cancelled".into();
                j.mib_per_s = 0.0;
            }),
            Err(e) => st.fail(&app2, id, e),
        }
        st.cancels.lock().unwrap().remove(&id);
    });
    Ok(id)
}

#[derive(Debug, Clone, Serialize)]
pub struct MagnetInfo {
    #[serde(flatten)]
    pub magnet: magnet::Magnet,
    pub route: Result<String, String>,
    pub notes: Vec<String>,
    pub rqbit: bool,
    pub seed: bool,
    pub tor: bool,
    /// A `.torrent` file is available (a `.torrent` link, or the magnet's `xs=` source).
    pub has_file: bool,
}

const TORRENT_MAX: usize = 16 * 1024 * 1024;

fn is_magnet(uri: &str) -> bool {
    uri.trim().to_ascii_lowercase().starts_with("magnet:?")
}

/// Fetch a `.torrent` file through the torrent route (every redirect hop re-checked).
async fn fetch_torrent(s: &WebSettings, socks: Option<&str>, url: &str) -> CmdResult<Vec<u8>> {
    use futures_util::StreamExt;
    let u = parse_url(url)?;
    let resolve = resolver(s.clone(), socks.map(str::to_string), Purpose::Torrent, Duration::from_secs(45));
    let (final_url, resp) = download::send(&u, &resolve, 0).await?;
    if !resp.status().is_success() {
        return Err(format!("{final_url}: HTTP {}", resp.status()));
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        body.extend_from_slice(&chunk.map_err(err)?);
        if body.len() > TORRENT_MAX {
            return Err("that file is too big to be a .torrent".into());
        }
    }
    Ok(body)
}

/// The torrent behind a magnet or a `.torrent` link, with the file's bytes when there is one.
async fn resolve_torrent(s: &WebSettings, socks: Option<&str>, uri: &str) -> CmdResult<(magnet::Magnet, Option<Vec<u8>>)> {
    if is_magnet(uri) {
        let m = magnet::parse(uri)?;
        if let Some(xs) = m.exact_source.clone() {
            // Optional: only used when it really is this torrent.
            if let Ok(b) = fetch_torrent(s, socks, &xs).await {
                if bencode::torrent_info(&b).is_ok_and(|t| t.info_hash == m.info_hash) {
                    return Ok((m, Some(b)));
                }
            }
        }
        return Ok((m, None));
    }
    let b = fetch_torrent(s, socks, uri).await?;
    let t = bencode::torrent_info(&b).map_err(|e| format!("not a .torrent file: {e}"))?;
    Ok((magnet::Magnet::from_torrent(t, uri.trim()), Some(b)))
}

/// What would happen with this magnet or `.torrent` link on the current torrent route.
#[tauri::command]
pub async fn web_magnet_info(app: AppHandle, uri: String) -> CmdResult<MagnetInfo> {
    let st = app.state::<WebState>();
    let s = st.settings();
    let (socks, _) = st.tor_socks();
    let probe = Url::parse("https://torrent.invalid/").unwrap();
    let r = route::resolve(&s, Purpose::Torrent, &probe, socks.as_deref()).and_then(|r| route::check(&r).map(|_| r));
    // A magnet is read locally; a .torrent link is fetched through the torrent route.
    let (m, has_file) = if is_magnet(&uri) {
        let m = magnet::parse(&uri)?;
        let has = m.exact_source.is_some();
        (m, has)
    } else {
        if let Err(e) = &r {
            return Err(format!("the torrent route is not ready, so the .torrent file was not fetched: {e}"));
        }
        let (m, b) = resolve_torrent(&s, socks.as_deref(), &uri).await?;
        (m, b.is_some())
    };
    let file = has_file.then(|| PathBuf::from("x.torrent"));
    let notes = match &r {
        Ok(r) => torrent::plan(&m, r, Path::new("."), 0, s.seed, file.as_deref()).map(|p| p.notes).unwrap_or_else(|e| vec![e]),
        Err(_) => vec![],
    };
    Ok(MagnetInfo { route: r.map(|r| r.label()), notes, rqbit: torrent::binary(&st.dir).is_file(), seed: s.seed, tor: s.routes.torrent == RouteChoice::Tor, has_file, magnet: m })
}

/// Download a magnet or `.torrent` link into the project with rqbit, through the torrent route.
#[tauri::command]
pub async fn web_torrent_start(app: AppHandle, uri: String, seed: Option<bool>) -> CmdResult<u64> {
    let st = app.state::<WebState>();
    let s = st.settings();
    let (out, root) = out_dir(&app, &s)?;
    let (socks, _) = st.tor_socks();
    let probe = Url::parse("https://torrent.invalid/").unwrap();
    let r = route::resolve(&s, Purpose::Torrent, &probe, socks.as_deref())?;
    route::check(&r)?;
    if matches!(r, Resolved::HttpProxy(_)) {
        return Err("I2P torrents need an I2P-aware client; they are not supported here".into());
    }
    let seed = seed.unwrap_or(s.seed);
    let uri = uri.trim().to_string();
    let (title, notes) = if is_magnet(&uri) {
        let m = magnet::parse(&uri)?;
        let notes = torrent::plan(&m, &r, &out, 0, seed, None)?.notes;
        (m.name.clone().unwrap_or_else(|| m.info_hash.clone()), notes)
    } else {
        let u = parse_url(&uri)?;
        (u.path_segments().and_then(|mut p| p.next_back().map(str::to_string)).filter(|t| !t.is_empty()).unwrap_or_else(|| "torrent".into()), vec![])
    };
    let tor_route = s.routes.torrent == RouteChoice::Tor;
    let id = st.add_job(&app, Job { kind: "torrent".into(), title, source: uri.clone(), route: r.label(), state: "checking".into(), notes, ..Default::default() });
    let cancel = Arc::new(AtomicBool::new(false));
    st.cancels.lock().unwrap().insert(id, cancel.clone());
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app2.state::<WebState>();
        let finish = |st: &WebState| {
            st.cancels.lock().unwrap().remove(&id);
            st.children.lock().unwrap().remove(&id);
        };
        match st.ensure_no_leak(&r, tor_route, &s).await {
            Ok(rep) => st.update(&app2, id, |j| j.leak = rep),
            Err(e) => {
                st.fail(&app2, id, e);
                finish(&st);
                return;
            }
        }
        // Only after the leak check: the .torrent file, if there is one.
        st.update(&app2, id, |j| j.detail = Some("getting the torrent".into()));
        let (m, bytes) = match resolve_torrent(&s, socks.as_deref(), &uri).await {
            Ok(v) => v,
            Err(e) => {
                st.fail(&app2, id, e);
                finish(&st);
                return;
            }
        };
        let bin = torrent::binary(&st.dir);
        if !bin.is_file() {
            st.update(&app2, id, |j| {
                j.state = "installing".into();
                j.detail = Some(format!("downloading rqbit {}", torrent::RQBIT_VERSION));
            });
            st.log(&app2, format!("downloading rqbit {} from GitHub (checksum-pinned)", torrent::RQBIT_VERSION));
            if let Err(e) = torrent::install(&st.dir).await {
                st.fail(&app2, id, format!("could not install rqbit: {e}"));
                finish(&st);
                return;
            }
            st.log(&app2, "rqbit installed");
        }
        let started = (|| -> CmdResult<(u16, PathBuf, torrent::Plan)> {
            let logs = st.dir.join("torrents");
            std::fs::create_dir_all(&logs).map_err(err)?;
            let stem: String = m.info_hash.chars().take(16).collect();
            // On a proxy route the file loses its UDP trackers first (UDP cannot go through SOCKS5).
            let file = match bytes {
                Some(b) => {
                    let b = if matches!(r, Resolved::Socks(_)) { bencode::strip_udp_trackers(&b)?.0 } else { b };
                    let p = logs.join(format!("{stem}.torrent"));
                    std::fs::write(&p, b).map_err(err)?;
                    Some(p)
                }
                None => None,
            };
            let port = free_port()?;
            let plan = torrent::plan(&m, &r, &out, port, seed, file.as_deref())?;
            std::fs::create_dir_all(&out).map_err(err)?;
            let log_path = logs.join(format!("{stem}.log"));
            let f = std::fs::File::create(&log_path).map_err(err)?;
            let child = Command::new(&bin)
                .args(&plan.args)
                .env("RUST_LOG", "info")
                .stdin(Stdio::null())
                .stdout(f.try_clone().map_err(err)?)
                .stderr(f)
                .spawn()
                .map_err(|e| format!("cannot start rqbit: {e}"))?;
            st.children.lock().unwrap().insert(id, child);
            Ok((port, log_path, plan))
        })();
        let (port, log_path, plan) = match started {
            Ok(v) => v,
            Err(e) => {
                st.fail(&app2, id, e);
                finish(&st);
                return;
            }
        };
        st.update(&app2, id, |j| {
            j.state = "running".into();
            j.notes = plan.notes.clone();
            if let Some(n) = &m.name {
                j.title = n.clone();
            }
            j.total = m.size.or(j.total);
            j.detail = None;
        });
        let mut name = m.name.clone().unwrap_or_default();
        let mut total = m.size;
        let started_at = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if cancel.load(Ordering::SeqCst) {
                let child = st.children.lock().unwrap().remove(&id);
                if let Some(mut ch) = child {
                    let _ = ch.kill();
                    let _ = ch.wait();
                }
                st.update(&app2, id, |j| {
                    j.state = "cancelled".into();
                    j.mib_per_s = 0.0;
                    j.detail = None;
                });
                break;
            }
            let exited = st.children.lock().unwrap().get_mut(&id).map(|c| c.try_wait());
            match torrent::poll(port).await {
                Ok(Some(stats)) => {
                    if !stats.name.is_empty() {
                        name = stats.name.clone();
                    }
                    total = Some(stats.total).filter(|t| *t > 0).or(total);
                    st.update(&app2, id, |j| {
                        if !stats.name.is_empty() {
                            j.title = stats.name.clone();
                        }
                        j.done = stats.done;
                        j.total = total;
                        j.mib_per_s = stats.mib_per_s;
                        j.peers = Some(stats.peers);
                        j.detail = (stats.peers == 0 && !stats.finished).then(|| "looking for peers".to_string());
                        if stats.finished && seed {
                            j.state = "seeding".into();
                        }
                        if let Some(e) = &stats.error {
                            j.error = Some(e.clone());
                        }
                    });
                }
                Ok(None) if started_at.elapsed() > Duration::from_secs(5) => st.update(&app2, id, |j| {
                    j.detail = Some(if matches!(r, Resolved::Socks(_)) {
                        "getting the torrent's metadata from peers (without DHT only tracker peers can send it; a .torrent link avoids this)".into()
                    } else {
                        "getting the torrent's metadata from peers".into()
                    })
                }),
                _ => {}
            }
            match exited {
                Some(Ok(Some(status))) => {
                    let path = (!name.is_empty()).then(|| out.join(&name)).filter(|p| p.exists());
                    if status.success() {
                        st.update(&app2, id, |j| {
                            j.state = "done".into();
                            j.mib_per_s = 0.0;
                            j.detail = None;
                            if let Some(t) = j.total {
                                j.done = t;
                            }
                            j.path = Some(rel_to(&root, path.as_deref().unwrap_or(&out)));
                        });
                    } else {
                        st.fail(&app2, id, format!("rqbit stopped ({status}): {}", tail(&log_path, 3)));
                    }
                    break;
                }
                Some(Err(e)) => {
                    st.fail(&app2, id, e.to_string());
                    break;
                }
                None if !cancel.load(Ordering::SeqCst) => {
                    // Removed by web_job_cancel.
                    st.update(&app2, id, |j| {
                        j.state = "cancelled".into();
                        j.mib_per_s = 0.0;
                        j.detail = None;
                    });
                    break;
                }
                _ => {}
            }
        }
        finish(&st);
    });
    Ok(id)
}

/// Hand a magnet or web link to the system (a real torrent client for seeding, or the browser).
#[tauri::command]
pub fn web_open_external(uri: String) -> CmdResult<()> {
    let ok = uri.starts_with("magnet:?") || Url::parse(&uri).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !ok {
        return Err("only magnet and web links can be opened outside the app".into());
    }
    Command::new("xdg-open").arg(&uri).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("xdg-open: {e}"))?;
    Ok(())
}

// ------------------------------------------------------------------ agent tools (ADR 0027 §7)

fn arg(a: &Value, k: &str) -> String {
    a.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

/// `web_search` / `web_fetch` exist only while "Let agents search the web" is on.
pub fn register_tools(app: &AppHandle) {
    let Some(mcp) = app.try_state::<super::mcp::McpState>() else { return };
    let gw = mcp.gateway.clone();
    gw.unregister_prefix("web_");
    let s = app.state::<WebState>().settings();
    if !s.agents_search {
        return;
    }
    let hidden = if s.agents_hidden { " .onion/.i2p addresses work when the user allows them." } else { "" };

    let a = app.clone();
    gw.register(ToolSpec::new(
        "web_search",
        "Search the web through the user's SearXNG, over the route they chose (direct, Tor, SOCKS or VPN). category: general (default), it, science, files, news, images, videos, music, map. Returns title, url and a one-line snippet per result (files may carry magnet links). Read a result with web_fetch. Agents cannot start downloads; give the user the link.",
        json!({ "type": "object", "required": ["query"], "properties": {
            "query": { "type": "string" }, "category": { "type": "string" }, "page": { "type": "integer", "minimum": 1 } } }),
        Safety::ReadOnly,
        move |args| {
            let page = args.get("page").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
            let cat = Some(arg(&args, "category")).filter(|c| !c.is_empty()).unwrap_or_else(|| "general".into());
            let out = tauri::async_runtime::block_on(search(&a, &arg(&args, "query"), &cat, page, "auto", true)).map_err(ToolError::Failed)?;
            let results: Vec<Value> = out.page.results.iter().take(10).map(|r| {
                let mut v = json!({ "title": r.title, "url": r.url });
                let snippet = one_line(&r.snippet, 160);
                if !snippet.is_empty() {
                    v["snippet"] = json!(snippet);
                }
                if let Some(m) = &r.magnet {
                    v["magnet"] = json!(m);
                    v["seeders"] = json!(r.seeders);
                    v["size"] = json!(r.size);
                }
                v
            }).collect();
            let mut res = json!({ "route": out.route, "results": results });
            if !out.page.suggestions.is_empty() {
                res["suggestions"] = json!(out.page.suggestions.iter().take(5).collect::<Vec<_>>());
            }
            if !out.page.answers.is_empty() {
                res["answers"] = json!(out.page.answers.iter().map(|a| one_line(a, 300)).collect::<Vec<_>>());
            }
            Ok(res)
        },
    ));

    let a = app.clone();
    gw.register(ToolSpec::new(
        "web_fetch",
        format!("Read a web page over the user's browse route; nothing is executed.{hidden} mode: min (default: main content as compact Markdown, links as text[n] with a list at the end), outline (headings with token sizes), section (one part: section=<heading> or section_index=<n>), data (facts: specs, prices, dates, tables), query (only passages matching query), links (all=true for the whole page), full. Use mode=outline first on long pages, then section. Long text is paged: follow `next` with page=N. max_chars defaults to 6000 (20000 for full)."),
        json!({ "type": "object", "required": ["url"], "properties": {
            "url": { "type": "string" },
            "mode": { "type": "string", "enum": ["min", "outline", "section", "data", "query", "links", "full"] },
            "section": { "type": "string" },
            "section_index": { "type": "integer", "minimum": 1 },
            "query": { "type": "string" },
            "page": { "type": "integer", "minimum": 1 },
            "max_chars": { "type": "integer", "minimum": 500 },
            "all": { "type": "boolean" } } }),
        Safety::ReadOnly,
        move |args| {
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                None => reader::ReadMode::Min,
                Some(m) => reader::ReadMode::parse(m).ok_or_else(|| ToolError::Failed(format!("unknown mode '{m}': use min, outline, section, data, query, links or full")))?,
            };
            let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::to_string).filter(|v| !v.trim().is_empty());
            let n = |k: &str| args.get(k).and_then(|v| v.as_u64()).map(|v| v as usize);
            let opts = reader::ReadOptions { mode, section: s("section"), section_index: n("section_index"), query: s("query"), page: n("page").unwrap_or(1), max_chars: n("max_chars").map(|m| m.max(500)), all: args.get("all").and_then(|v| v.as_bool()).unwrap_or(false) };
            let out = tauri::async_runtime::block_on(fetch(&a, &arg(&args, "url"), true, false, &opts)).map_err(ToolError::Failed)?;
            Ok(tool_page(&out))
        },
    ));
}

/// Whitespace collapsed and cut at `max` characters.
fn one_line(s: &str, max: usize) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > max {
        format!("{}…", t.chars().take(max - 1).collect::<String>().trim_end())
    } else {
        t
    }
}

/// What an agent gets back from `web_fetch`: the text (with its link list) and
/// just enough about it to decide what to ask for next.
fn tool_page(out: &FetchOut) -> Value {
    let p = &out.page;
    let mut v = json!({
        "url": p.url, "title": p.title, "mode": p.mode, "route": out.route,
        "text": p.text_with_links(),
        "tokens_estimate": p.tokens_estimate, "original_bytes": p.original_bytes, "reduction": p.reduction,
        "truncated": p.truncated,
    });
    if p.pages > 1 {
        v["page"] = json!(p.page);
        v["pages"] = json!(p.pages);
    }
    if let Some(n) = &p.next {
        v["next"] = json!(n);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_agent_view() {
        assert_eq!(parse_url("example.com/x").unwrap().as_str(), "https://example.com/x");
        assert_eq!(parse_url("abc.onion").unwrap().as_str(), "http://abc.onion/");
        assert_eq!(parse_url("stats.i2p/x").unwrap().as_str(), "http://stats.i2p/x");
        assert_eq!(parse_url("https://abc.onion").unwrap().as_str(), "https://abc.onion/");
        assert!(is_loopback_url(&Url::parse("http://127.0.0.1:8888").unwrap()));
        assert!(is_loopback_url(&Url::parse("http://localhost:8888").unwrap()));
        assert!(!is_loopback_url(&Url::parse("https://searx.example").unwrap()));
        let s = WebSettings { allow_onion: true, allow_i2p: true, ..Default::default() };
        let v = agent_view(s.clone());
        assert!(!v.allow_onion && !v.allow_i2p);
        let v = agent_view(WebSettings { agents_hidden: true, ..s });
        assert!(v.allow_onion && v.allow_i2p);
    }

    #[test]
    fn compact_tool_output() {
        assert_eq!(one_line("  a\n b\t c ", 160), "a b c");
        assert_eq!(one_line(&"word ".repeat(100), 20), "word word word word…");
        let html = "<html><head><title>T</title></head><body><main><h1>Pins</h1><p>GPIO 2 drives the LED, and GPIO 0 is a strapping pin, so keep it free.</p><p>See <a href='https://docs.example/x'>docs</a>.</p></main></body></html>";
        let url = Url::parse("https://example.com/p").unwrap();
        let page = reader::read_page(html, "text/html", &url, &reader::ReadOptions::default());
        let v = tool_page(&FetchOut { page, route: "direct".into(), content_type: "text/html".into() });
        assert_eq!(v["mode"], "min");
        assert!(v["text"].as_str().unwrap().ends_with("See docs[1].\n\nLinks:\n[1] https://docs.example/x"), "{v}");
        assert!(v.get("pages").is_none() && v.get("next").is_none() && v.get("links").is_none());
        assert!(v["reduction"].as_str().unwrap().ends_with('%'));
    }

    #[test]
    fn search_proxy_per_route() {
        let mut s = WebSettings::default();
        assert_eq!(search_proxy(&s, None).unwrap().0, None);
        s.routes.search = RouteChoice::Tor;
        assert!(search_proxy(&s, None).is_err(), "no Tor, no search");
        assert_eq!(search_proxy(&s, Some("127.0.0.1:19050")).unwrap(), (Some("socks5h://127.0.0.1:19050".into()), "Tor".into(), true));
        s.routes.search = RouteChoice::Interface;
        assert!(search_proxy(&s, None).is_err());
    }
}
