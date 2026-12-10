//! More voices for the voice bus (docs/integration.md §31): the full Piper
//! voice catalogue, the optional Kitten TTS engine (sherpa-onnx), and the
//! cloud voice (an OpenAI-compatible `/v1/audio/speech` server; off by
//! default, config in `<app data>/voice/cloud.json`, API key in the key
//! vault as `voice:cloud`). The queue itself lives in the webview
//! (`src/lib/assistant/voicebus.svelte.ts`); synthesis reuses `voice_speak`.
//!
//! Downloads only start from a click after the plan (with its size) was
//! shown, stream size-capped to a `.part` file, and are hash-checked before
//! they are installed. One download at a time.

use crate::CmdResult;
use mn_voice::catalog::{self, CatalogVoice};
use mn_voice::cloud::{self, CloudVoiceConfig, Quote};
use mn_voice::download::{self, DownloadPlan};
use mn_voice::sherpa::{self, Kitten};
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Emitter, Manager, State};

pub struct VoiceBusState {
    app_data: PathBuf,
    downloading: AtomicBool,
}

impl VoiceBusState {
    pub fn new(app_data: &Path) -> Self {
        Self { app_data: app_data.to_path_buf(), downloading: AtomicBool::new(false) }
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(20))).timeout_global(Some(Duration::from_secs(60))).user_agent("makers-notebook").build().into()
}

fn get_text(url: &str, max: u64) -> CmdResult<String> {
    let mut resp = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut().with_config().limit(max).read_to_string().map_err(|e| format!("{url}: {e}"))
}

pub fn catalog_cache(app_data: &Path) -> PathBuf {
    download::voice_root(app_data).join("catalog.json")
}

/// The cached catalogue is used for a day unless a refresh is asked for.
pub fn cache_is_fresh(path: &Path, now: SystemTime) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age < Duration::from_secs(24 * 3600))
}

fn load_catalog(app_data: &Path, refresh: bool) -> CmdResult<Vec<CatalogVoice>> {
    let cache = catalog_cache(app_data);
    let text = if !refresh && cache_is_fresh(&cache, SystemTime::now()) {
        std::fs::read_to_string(&cache).map_err(|e| e.to_string())?
    } else {
        match get_text(catalog::CATALOG_URL, catalog::MAX_CATALOG_BYTES as u64) {
            Ok(t) => {
                if let Some(d) = cache.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = std::fs::write(&cache, &t);
                t
            }
            // Offline: fall back to an old copy if there is one.
            Err(e) => std::fs::read_to_string(&cache).map_err(|_| e)?,
        }
    };
    let mut v = catalog::parse_catalog(&text).map_err(|e| e.to_string())?;
    catalog::mark_installed(app_data, &mut v);
    Ok(v)
}

/// Every Piper voice: language, quality, size, installed. Fetches
/// voices.json (about 250 kB) at most once a day.
#[tauri::command]
pub async fn voice_catalog(refresh: Option<bool>, v: State<'_, VoiceBusState>) -> CmdResult<Vec<CatalogVoice>> {
    let app_data = v.app_data.clone();
    blocking(move || load_catalog(&app_data, refresh.unwrap_or(false))).await
}

fn catalog_plan(app_data: &Path, id: &str) -> CmdResult<DownloadPlan> {
    if !mn_voice::tts::valid_voice_id(id) {
        return Err("unknown voice".into());
    }
    let voices = load_catalog(app_data, false)?;
    let voice = catalog::find(&voices, id).ok_or("unknown voice")?;
    let tree = get_text(&format!("{}/{}", catalog::CATALOG_TREE_API, voice.folder), 256 * 1024)?;
    catalog::plan_voice(app_data, voice, &tree).map_err(|e| e.to_string())
}

/// What installing one catalogue voice would fetch, with its size. Nothing
/// is downloaded except the folder listing.
#[tauri::command]
pub async fn voice_catalog_plan(id: String, v: State<'_, VoiceBusState>) -> CmdResult<DownloadPlan> {
    let app_data = v.app_data.clone();
    blocking(move || catalog_plan(&app_data, &id)).await
}

fn run_plan(app: &AppHandle, app_data: &Path, plan: &DownloadPlan) -> CmdResult<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(20))).user_agent("makers-notebook").build().into();
    let cancel = AtomicBool::new(false);
    for item in &plan.items {
        let part = download::voice_root(app_data).join(".dl").join(format!("{}.part", item.name));
        let mut resp = agent.get(&item.url).call().map_err(|e| format!("{}: {e}", item.url))?;
        let reader = resp.body_mut().with_config().limit(item.size + 1).reader();
        let (pid, name, total) = (plan.id.clone(), item.name.clone(), item.size);
        crate::voice::stream_to_part(reader, &part, item.size, &cancel, &mut |done| {
            let _ = app.emit("voice://download", json!({ "plan": pid, "name": name, "done": done, "total": total }));
        })?;
        download::install(item, &part).map_err(|e| e.to_string())?;
    }
    let _ = app.emit("voice://download", json!({ "plan": plan.id, "name": "", "done": plan.total_bytes, "total": plan.total_bytes, "finished": true }));
    Ok(())
}

async fn guarded(v: &State<'_, VoiceBusState>, app: AppHandle, make: impl FnOnce(&Path) -> CmdResult<DownloadPlan> + Send + 'static) -> CmdResult<()> {
    if v.downloading.swap(true, Ordering::SeqCst) {
        return Err("a voice download is already running".into());
    }
    let app_data = v.app_data.clone();
    let res = blocking(move || {
        let plan = make(&app_data)?;
        run_plan(&app, &app_data, &plan)
    })
    .await;
    v.downloading.store(false, Ordering::SeqCst);
    res
}

/// Download, verify and install one catalogue voice (after its plan was shown).
#[tauri::command]
pub async fn voice_catalog_install(id: String, app: AppHandle, v: State<'_, VoiceBusState>) -> CmdResult<()> {
    guarded(&v, app, move |d| catalog_plan(d, &id)).await
}

/// Delete one installed Piper voice (model + config).
#[tauri::command]
pub fn voice_catalog_remove(id: String, v: State<'_, VoiceBusState>) -> CmdResult<()> {
    if !mn_voice::tts::valid_voice_id(&id) {
        return Err("unknown voice".into());
    }
    let dir = download::voices_dir(&v.app_data);
    for f in [format!("{id}.onnx"), format!("{id}.onnx.json")] {
        let p = dir.join(f);
        if p.exists() {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub struct EngineInfo {
    id: &'static str,
    label: &'static str,
    available: bool,
    detail: String,
    /// Download size when not installed.
    download: Option<String>,
    license: &'static str,
}

fn engines(app_data: &Path) -> Vec<EngineInfo> {
    let k = Kitten::info(app_data);
    let plan = sherpa::kitten_plan(app_data, std::env::consts::OS, std::env::consts::ARCH);
    vec![
        EngineInfo { id: "kitten", label: "Kitten TTS (sherpa-onnx)", available: k.available, detail: k.detail, download: plan.map(|p| p.total_human), license: "Apache-2.0" },
        EngineInfo {
            id: "kokoro",
            label: "Kokoro-82M",
            available: false,
            detail: "Not offered: too slow on this CPU (real-time factor 0.87 at best). See the voice docs.".into(),
            download: None,
            license: "Apache-2.0",
        },
    ]
}

/// Optional local engines beyond espeak-ng and Piper.
#[tauri::command]
pub async fn voice_engines(v: State<'_, VoiceBusState>) -> CmdResult<Vec<EngineInfo>> {
    let app_data = v.app_data.clone();
    blocking(move || Ok(engines(&app_data))).await
}

#[tauri::command]
pub fn voice_kitten_plan(v: State<'_, VoiceBusState>) -> CmdResult<DownloadPlan> {
    sherpa::kitten_plan(&v.app_data, std::env::consts::OS, std::env::consts::ARCH).ok_or_else(|| "Kitten TTS has no pinned build for this platform".to_string())
}

#[tauri::command]
pub async fn voice_kitten_install(app: AppHandle, v: State<'_, VoiceBusState>) -> CmdResult<()> {
    guarded(&v, app, |d| sherpa::kitten_plan(d, std::env::consts::OS, std::env::consts::ARCH).ok_or_else(|| "Kitten TTS has no pinned build for this platform".to_string())).await
}

/// The privacy firewall check for cloud voices: any secret finding refuses.
pub fn firewall(text: &str) -> Result<(), String> {
    let r = mn_privacy::scan_text(text);
    match r.findings.first() {
        Some(f) => Err(format!("it looks like it holds a secret ({})", f.kind)),
        None => Ok(()),
    }
}

#[derive(Serialize)]
pub struct CloudView {
    config: CloudVoiceConfig,
    quote: Option<Quote>,
    refused: Option<String>,
}

/// The key vault name of the cloud voice's API key.
pub const CLOUD_SECRET: &str = "voice:cloud";

pub fn cloud_path(app_data: &Path) -> PathBuf {
    download::voice_root(app_data).join("cloud.json")
}

/// What a line would cost with `config`, or why it would be refused.
pub fn quote_for(config: CloudVoiceConfig, text: &str) -> CloudView {
    match cloud::gate(&config, text, &firewall) {
        Ok(q) => CloudView { config, quote: Some(q), refused: None },
        Err(r) => CloudView { config, quote: None, refused: Some(r.message()) },
    }
}

/// What a line would cost with the saved cloud voice. Never calls out.
#[tauri::command]
pub fn voice_cloud_quote(text: String, v: State<'_, VoiceBusState>) -> CloudView {
    quote_for(CloudVoiceConfig::load(&cloud_path(&v.app_data)), &text)
}

fn vault_key(app: &AppHandle) -> Option<String> {
    app.try_state::<crate::remote::RemoteState>()?.with_vault(|v| v.secret(CLOUD_SECRET)).ok().flatten().map(|k| k.to_string())
}

/// The saved cloud voice settings and whether a key is stored (never the key).
#[tauri::command]
pub fn voice_cloud_get(app: AppHandle, v: State<'_, VoiceBusState>) -> serde_json::Value {
    let has_key = app.try_state::<crate::remote::RemoteState>().and_then(|r| r.with_vault(|v| v.has_secret(CLOUD_SECRET)).ok());
    json!({ "config": CloudVoiceConfig::load(&cloud_path(&v.app_data)), "has_key": has_key, "voices": cloud::OPENAI_VOICES })
}

/// Save the cloud voice settings; the API key (when given) goes to the key vault.
#[tauri::command]
pub fn voice_cloud_set(config: CloudVoiceConfig, key: Option<String>, app: AppHandle, v: State<'_, VoiceBusState>) -> CmdResult<serde_json::Value> {
    config.validate()?;
    if let Some(k) = key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        if k.len() > 400 || k.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("that does not look like an API key".into());
        }
        app.state::<crate::remote::RemoteState>().with_vault(|v| v.set_secret(CLOUD_SECRET, k)).map_err(|e| format!("{e}. Unlock the key vault in Settings > Keys first."))?;
    }
    config.save(&cloud_path(&v.app_data)).map_err(|e| e.to_string())?;
    Ok(voice_cloud_get(app, v))
}

#[tauri::command]
pub fn voice_cloud_forget_key(app: AppHandle, v: State<'_, VoiceBusState>) -> CmdResult<serde_json::Value> {
    app.state::<crate::remote::RemoteState>().with_vault(|v| v.remove_secret(CLOUD_SECRET))?;
    Ok(voice_cloud_get(app, v))
}

/// Build the cloud voice for one line, after every check: on, not code,
/// no secret, and the constitution's cloud-send review (project data only
/// leaves when "send project data to the cloud" is on; proactive lines ask
/// outside Delegate). `Err` says why, and the caller speaks locally.
pub fn cloud_tts(app: &AppHandle, text: &str, purpose: mn_assistant::speech::SpeakPurpose) -> Result<cloud::CloudTts, String> {
    use mn_assistant::constitution::{Origin, Verdict};
    use mn_assistant::speech::SpeakPurpose as P;
    let app_data = app.state::<crate::AppState>().data_dir.clone();
    let cfg = CloudVoiceConfig::load(&cloud_path(&app_data));
    cloud::gate(&cfg, text, &firewall).map_err(|r| r.message())?;
    let origin = match purpose {
        P::Alert | P::Briefing => Origin::Proactive,
        P::Test => Origin::UserCommand,
        _ => Origin::UserChat,
    };
    let dest = format!("cloud voice {}", cfg.provider);
    match crate::assistant::review_cloud_send(app, &dest, text, purpose != P::Test, origin) {
        Verdict::Allow => {}
        Verdict::AskUser { why } | Verdict::Refuse { why, .. } => return Err(format!("not sent to the cloud voice: {why}")),
    }
    let key = vault_key(app).unwrap_or_default();
    Ok(cloud::CloudTts::new(cfg, &key, cloud::http_transport()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_cache_is_fresh_for_a_day() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.json");
        assert!(!cache_is_fresh(&p, SystemTime::now()));
        std::fs::write(&p, "{}").unwrap();
        assert!(cache_is_fresh(&p, SystemTime::now()));
        assert!(!cache_is_fresh(&p, SystemTime::now() + Duration::from_secs(25 * 3600)));
    }

    #[test]
    fn cloud_voice_is_off_by_default_and_the_firewall_refuses_secrets() {
        let d = tempfile::tempdir().unwrap();
        let v = quote_for(CloudVoiceConfig::load(&cloud_path(d.path())), "Build passed.");
        assert!(!v.config.enabled && v.quote.is_none());
        assert_eq!(v.refused.as_deref(), Some("Cloud voices are off."));
        assert!(firewall("all fine here").is_ok());
        assert!(firewall("AKIAIOSFODNN7EXAMPLE is my AWS key").is_err() || firewall("ghp_0123456789abcdefghijklmnopqrstuvwxyzAB").is_err());
        // Saved settings are what the quote uses (no key in the file).
        let cfg = CloudVoiceConfig { enabled: true, usd_per_million_chars: 30.0, ..CloudVoiceConfig::default() };
        cfg.save(&cloud_path(d.path())).unwrap();
        let v = quote_for(CloudVoiceConfig::load(&cloud_path(d.path())), "Build passed.");
        assert_eq!(v.quote.unwrap().text, "$0.0004 for 13 characters");
        assert!(!std::fs::read_to_string(cloud_path(d.path())).unwrap().contains("key"));
    }

    #[test]
    fn engines_list_kitten_and_explain_kokoro() {
        let d = tempfile::tempdir().unwrap();
        let e = engines(d.path());
        assert_eq!(e[0].id, "kitten");
        assert!(!e[0].available);
        assert!(e[1].detail.contains("0.87"));
    }

    #[test]
    fn bad_voice_ids_are_refused_before_any_network() {
        let d = tempfile::tempdir().unwrap();
        assert!(catalog_plan(d.path(), "../../etc/passwd").is_err());
        assert!(catalog_plan(d.path(), "--help").is_err());
    }
}
