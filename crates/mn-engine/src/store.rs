//! Model store (`<engine dir>/models/`): `index.json`, Hugging Face downloads
//! with `Range` resume, SHA-256 verification, cancellation, cache import scan
//! and copy, and model deletion (ADR 0024 §3).

use crate::catalog;
use crate::{now_ms, sha256_file, EngineDir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Default Hugging Face base URL.
pub const HF_BASE_URL: &str = "https://huggingface.co";

/// Minimum file size considered when scanning external caches for models (50 MB).
pub const MIN_IMPORT_BYTES: u64 = 50_000_000;

/// How a model entered the local store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSource {
    Hf,
    Import,
}

impl ModelSource {
    /// String label (`"hf"` or `"import"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hf => "hf",
            Self::Import => "import",
        }
    }
}

/// One installed model entry in `<engine dir>/models/index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// `<repo-short>:<quant>`, e.g. `Qwen3.5-4B:UD-Q4_K_XL`.
    pub id: String,
    /// Path relative to `<engine dir>/models/`.
    pub path: String,
    pub bytes: u64,
    #[serde(default)]
    pub sha256: String,
    pub source: ModelSource,
    pub repo: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj: Option<String>,
    pub added_ms: u64,
}

/// External cache directories scanned by `import`.
#[derive(Debug, Clone, Default)]
pub struct ScanRoots {
    pub lmstudio: Option<PathBuf>,
    pub hf_hub: Option<PathBuf>,
    pub llama_cache: Option<PathBuf>,
}

impl ScanRoots {
    /// Resolve default cache locations from environment variables and the user's home directory.
    pub fn from_env() -> Self {
        let home = dirs::home_dir();
        let lmstudio = home.as_ref().map(|h| h.join(".lmstudio/models"));
        let hf_hub = std::env::var_os("HF_HUB_CACHE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HF_HOME")
                    .filter(|v| !v.is_empty())
                    .map(|v| PathBuf::from(v).join("hub"))
            })
            .or_else(|| home.as_ref().map(|h| h.join(".cache/huggingface/hub")));
        let llama_cache = std::env::var_os("LLAMA_CACHE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".cache/llama.cpp")));

        Self {
            lmstudio,
            hf_hub,
            llama_cache,
        }
    }
}

/// A model file discovered in an external cache (LM Studio, Hugging Face hub, or llama.cpp).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportCandidate {
    pub id: String,
    pub repo: String,
    pub file: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub mmproj_path: Option<PathBuf>,
    pub origin: String,
}

/// Load `<engine dir>/models/index.json`, returning an empty list if absent.
pub fn load_index(dir: &EngineDir) -> Result<Vec<ModelEntry>, String> {
    let path = dir.models_index();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Atomically save `<engine dir>/models/index.json`.
pub fn save_index(dir: &EngineDir, entries: &[ModelEntry]) -> Result<(), String> {
    let models_dir = dir.models_dir();
    fs::create_dir_all(&models_dir).map_err(|e| format!("{}: {e}", models_dir.display()))?;
    let path = dir.models_index();
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    fs::write(&tmp, &json).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Insert or replace an entry with the same `id` in `<engine dir>/models/index.json`.
pub fn upsert_entry(dir: &EngineDir, entry: ModelEntry) -> Result<(), String> {
    let mut list = load_index(dir)?;
    if let Some(existing) = list.iter_mut().find(|e| e.id == entry.id) {
        *existing = entry;
    } else {
        list.push(entry);
    }
    save_index(dir, &list)
}

/// Find an installed model by `id` in `<engine dir>/models/index.json`.
pub fn find_installed(dir: &EngineDir, id: &str) -> Result<Option<ModelEntry>, String> {
    Ok(load_index(dir)?.into_iter().find(|e| e.id == id))
}

/// Derive a `<repo-short>:<quant>` model identifier from `repo` (`owner/name`) and `file`.
pub fn derive_model_id(repo: &str, file: &str) -> String {
    if let Some(cat) = catalog::find_by_repo_and_file(repo, file) {
        return cat.id;
    }
    let repo_name = repo.rsplit('/').next().unwrap_or(repo);
    let repo_short = strip_gguf_suffix(repo_name);
    let stem = file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF")).unwrap_or(file);

    let prefix = format!("{repo_short}-");
    let quant = if stem.len() > prefix.len() && stem[..prefix.len()].eq_ignore_ascii_case(&prefix) {
        &stem[prefix.len()..]
    } else if let Some(idx) = stem.find("UD-") {
        &stem[idx..]
    } else if let Some((_, rhs)) = stem.rsplit_once(['-', '.']) {
        rhs
    } else {
        "GGUF"
    };

    format!("{repo_short}:{quant}")
}

fn strip_gguf_suffix(name: &str) -> &str {
    for suffix in ["-GGUF", "-gguf", "_GGUF", "_gguf"] {
        if let Some(s) = name.strip_suffix(suffix) {
            if !s.is_empty() {
                return s;
            }
        }
    }
    name
}

/// Resolved details of a model pull target (`<catalog id>` or `<owner>/<repo>:<file>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullSpec {
    pub id: String,
    pub repo: String,
    pub file: String,
    pub mmproj: Option<String>,
    pub sha256: Option<String>,
}

/// Parse a `pull` target (`<catalog id>` or `<owner>/<repo>:<file>`).
pub fn resolve_pull_spec(spec: &str) -> Result<PullSpec, String> {
    if let Some(cat) = catalog::find_by_id(spec) {
        let sha256 = (!cat.sha256.is_empty()).then_some(cat.sha256);
        return Ok(PullSpec {
            id: cat.id,
            repo: cat.repo,
            file: cat.file,
            mmproj: cat.mmproj,
            sha256,
        });
    }
    if let Some((repo, file)) = spec.split_once(':') {
        let valid_repo = repo.split_once('/').is_some_and(|(o, r)| !o.is_empty() && !r.is_empty());
        if valid_repo && !file.is_empty() && !file.contains('/') && !file.contains("..") {
            let id = derive_model_id(repo, file);
            let cat = catalog::find_by_repo_and_file(repo, file);
            let mmproj = cat.as_ref().and_then(|c| c.mmproj.clone());
            let sha256 = cat
                .and_then(|c| (!c.sha256.is_empty()).then_some(c.sha256));
            return Ok(PullSpec {
                id,
                repo: repo.to_string(),
                file: file.to_string(),
                mmproj,
                sha256,
            });
        }
    }
    Err(format!(
        "unknown model spec {spec:?} (expected a catalog id like 'Qwen3.5-4B:UD-Q4_K_XL' or 'owner/repo:file.gguf')"
    ))
}

#[derive(Debug, Deserialize)]
struct HfTreeItem {
    path: String,
    #[serde(default)]
    lfs: Option<HfLfsInfo>,
}

#[derive(Debug, Deserialize)]
struct HfLfsInfo {
    oid: String,
}

/// Query `<base_url>/api/models/<owner>/<repo>/tree/main` for the LFS SHA-256 of `file`.
pub fn fetch_hf_lfs_sha256(base_url: &str, repo: &str, file: &str) -> Result<Option<String>, String> {
    let url = format!(
        "{}/api/models/{}/tree/main",
        base_url.trim_end_matches('/'),
        repo.trim_matches('/')
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .proxy(None)
        .user_agent("makers-notebook-engine")
        .build()
        .into();
    let mut resp = agent.get(&url).call().map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(format!("{url}: HTTP {status}"));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(10 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("{url}: {e}"))?;
    let items: Vec<HfTreeItem> =
        serde_json::from_slice(&body).map_err(|e| format!("{url}: invalid JSON: {e}"))?;
    for item in items {
        if item.path == file {
            if let Some(lfs) = item.lfs {
                let hex = lfs.oid.strip_prefix("sha256:").unwrap_or(&lfs.oid).to_ascii_lowercase();
                if !hex.is_empty() {
                    return Ok(Some(hex));
                }
            }
        }
    }
    Ok(None)
}

/// Download a single file with `<dest>.part` resumption via HTTP `Range`, progress
/// reporting, cancellation, and optional SHA-256 verification.
///
/// Returns `(bytes_written, sha256_hex)`.
pub fn download_file_resumable(
    url: &str,
    dest: &Path,
    expected_sha256: Option<&str>,
    cancel: &AtomicBool,
    on_progress: &dyn Fn(u64, u64),
) -> Result<(u64, String), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("download cancelled".into());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let part_path = dest_part_path(dest);
    let existing_len = part_path.metadata().map(|m| m.len()).unwrap_or(0);

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .user_agent("makers-notebook-engine")
        .build()
        .into();

    let mut req = agent.get(url);
    if existing_len > 0 {
        req = req.header("Range", &format!("bytes={existing_len}-"));
    }
    let mut resp = req.call().map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status().as_u16();

    // 416 Range Not Satisfiable when the .part file is already complete.
    if status != 416 {
        let (mut file, mut done, total) = match status {
            206 if existing_len > 0 => {
                let total = parse_content_range_total(&resp)
                    .or_else(|| parse_content_length(&resp).map(|cl| existing_len + cl))
                    .unwrap_or(existing_len);
                let f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&part_path)
                    .map_err(|e| format!("{}: {e}", part_path.display()))?;
                (f, existing_len, total)
            }
            200 => {
                let total = parse_content_length(&resp).unwrap_or(0);
                let f = File::create(&part_path)
                    .map_err(|e| format!("{}: {e}", part_path.display()))?;
                (f, 0u64, total)
            }
            other => {
                return Err(format!("{url}: HTTP {other}"));
            }
        };

        on_progress(done, total);
        let mut reader = resp.body_mut().as_reader();
        let mut buf = [0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = file.flush();
                return Err("download cancelled".into());
            }
            let n = reader.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .map_err(|e| format!("{}: {e}", part_path.display()))?;
            done += n as u64;
            on_progress(done, total.max(done));
        }
        file.flush()
            .map_err(|e| format!("{}: {e}", part_path.display()))?;
    }

    let (bytes, actual_sha256) = sha256_file(&part_path)?;
    if let Some(expected) = expected_sha256.filter(|s| !s.is_empty()) {
        let expected_clean = expected.strip_prefix("sha256:").unwrap_or(expected);
        if !actual_sha256.eq_ignore_ascii_case(expected_clean) {
            let _ = fs::remove_file(&part_path);
            return Err(format!(
                "SHA-256 mismatch for {}: expected {}, got {}",
                dest.display(),
                expected_clean,
                actual_sha256
            ));
        }
    }

    // A sealed (read-only) earlier copy is replaced by the engine itself.
    crate::integrity::unseal(dest)?;
    fs::rename(&part_path, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok((bytes, actual_sha256))
}

fn dest_part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn parse_content_length(resp: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    resp.headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_content_range_total(resp: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    let header = resp.headers().get("content-range")?.to_str().ok()?;
    let (_, total_str) = header.rsplit_once('/')?;
    total_str.trim().parse::<u64>().ok()
}

/// Pull a model from Hugging Face (or a custom `base_url` in tests), verify its LFS
/// SHA-256, and record it in `<engine dir>/models/index.json`.
///
/// The vision projector (`mmproj`) is fetched only with `include_mmproj`: it adds
/// 0.7-1 GB on disk and takes VRAM when loaded, and text use does not need it.
pub fn pull_model(
    dir: &EngineDir,
    spec: &str,
    base_url: &str,
    include_mmproj: bool,
    cancel: &AtomicBool,
    on_progress: &dyn Fn(u64, u64),
) -> Result<ModelEntry, String> {
    let entry = pull_into_root(&dir.models_dir(), spec, base_url, include_mmproj, cancel, on_progress)?;
    upsert_entry(dir, entry.clone())?;
    record_installed(dir, crate::library::DEFAULT_LIBRARY_ID, &dir.models_dir(), &entry);
    Ok(entry)
}

/// Download a model under `<root>/<owner>/<repo>/<file>` (resumable, SHA-256
/// verified) without touching any index; `path`/`mmproj` are relative to `root`.
pub fn pull_into_root(
    root: &Path,
    spec: &str,
    base_url: &str,
    include_mmproj: bool,
    cancel: &AtomicBool,
    on_progress: &dyn Fn(u64, u64),
) -> Result<ModelEntry, String> {
    let PullSpec {
        id,
        repo,
        file,
        mmproj: mmproj_opt,
        sha256: catalog_sha,
    } = resolve_pull_spec(spec)?;
    let (owner, repo_name) = repo
        .split_once('/')
        .ok_or_else(|| format!("invalid repo {repo:?}"))?;
    validate_rel_segment(owner)?;
    validate_rel_segment(repo_name)?;
    validate_rel_segment(&file)?;

    let tree_sha = fetch_hf_lfs_sha256(base_url, &repo, &file)?;
    let expected_sha = tree_sha.or(catalog_sha);

    let rel_path = format!("{owner}/{repo_name}/{file}");
    let dest_path = root.join(&rel_path);
    let url = format!(
        "{}/{owner}/{repo_name}/resolve/main/{file}",
        base_url.trim_end_matches('/')
    );
    let (bytes, sha256) =
        download_file_resumable(&url, &dest_path, expected_sha.as_deref(), cancel, on_progress)?;

    let mut mmproj_rel = None;
    if let Some(mm_file) = mmproj_opt.filter(|_| include_mmproj) {
        validate_rel_segment(&mm_file)?;
        let mm_rel = format!("{owner}/{repo_name}/{mm_file}");
        let mm_dest = root.join(&mm_rel);
        if mm_dest.is_file() {
            mmproj_rel = Some(mm_rel);
        } else {
            let mm_sha = fetch_hf_lfs_sha256(base_url, &repo, &mm_file).ok().flatten();
            let mm_url = format!(
                "{}/{owner}/{repo_name}/resolve/main/{mm_file}",
                base_url.trim_end_matches('/')
            );
            // Download projector if the endpoint serves it; ignore 404 on minimal mirrors.
            match download_file_resumable(&mm_url, &mm_dest, mm_sha.as_deref(), cancel, &|_, _| {}) {
                Ok(_) => mmproj_rel = Some(mm_rel),
                Err(e) if e.contains("HTTP 404") => {}
                Err(e) => return Err(e),
            }
        }
    }

    let entry = ModelEntry {
        id,
        path: rel_path,
        bytes,
        sha256,
        source: ModelSource::Hf,
        repo,
        file,
        mmproj: mmproj_rel,
        added_ms: now_ms(),
    };
    Ok(entry)
}

/// Immutable core: record a verified install (the model's checked SHA-256;
/// the projector is hashed now) and make the files read-only. Best effort:
/// a file left unrecorded is still checked, and recorded, at its first load.
pub(crate) fn record_installed(dir: &EngineDir, library_id: &str, root: &Path, entry: &ModelEntry) {
    let _ = crate::integrity::record_install(dir, library_id, &entry.path, &root.join(&entry.path), Some(&entry.sha256), true);
    if let Some(mm) = &entry.mmproj {
        let _ = crate::integrity::record_install(dir, library_id, mm, &root.join(mm), None, true);
    }
}

fn validate_rel_segment(seg: &str) -> Result<(), String> {
    if seg.is_empty()
        || seg == "."
        || seg == ".."
        || seg.contains('/')
        || seg.contains('\\')
        || seg.contains('\0')
    {
        return Err(format!("unsafe path segment {seg:?}"));
    }
    Ok(())
}

/// Scan the configured cache roots (LM Studio, Hugging Face hub cache, llama.cpp cache)
/// for importable `.gguf` models (>= 50 MB, excluding `mmproj-*`).
pub fn scan_imports(roots: &ScanRoots) -> Vec<ImportCandidate> {
    let mut out = Vec::new();
    let mut seen_ids = BTreeSet::new();

    if let Some(lm) = &roots.lmstudio {
        for cand in scan_lmstudio_root(lm) {
            if seen_ids.insert((cand.repo.clone(), cand.file.clone())) {
                out.push(cand);
            }
        }
    }
    if let Some(hf) = &roots.hf_hub {
        for cand in scan_hf_hub_root(hf) {
            if seen_ids.insert((cand.repo.clone(), cand.file.clone())) {
                out.push(cand);
            }
        }
    }
    if let Some(lc) = &roots.llama_cache {
        for cand in scan_llama_cache_root(lc) {
            if seen_ids.insert((cand.repo.clone(), cand.file.clone())) {
                out.push(cand);
            }
        }
    }
    out
}

fn is_candidate_gguf(path: &Path) -> Option<(String, u64)> {
    let file_name = path.file_name()?.to_str()?.to_string();
    let lower = file_name.to_ascii_lowercase();
    if !lower.ends_with(".gguf") || lower.starts_with("mmproj-") {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() < MIN_IMPORT_BYTES {
        return None;
    }
    Some((file_name, meta.len()))
}

pub(crate) fn find_sibling_mmproj(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut mmprojs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| {
                    let l = n.to_ascii_lowercase();
                    l.starts_with("mmproj-") && l.ends_with(".gguf")
                })
                && fs::metadata(p).is_ok_and(|m| m.is_file())
        })
        .collect();
    mmprojs.sort();
    mmprojs
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("mmproj-F16.gguf"))
        })
        .cloned()
        .or_else(|| mmprojs.into_iter().next())
}

fn scan_lmstudio_root(root: &Path) -> Vec<ImportCandidate> {
    let mut files = Vec::new();
    collect_files_recursive(root, &mut files, 0);
    let mut out = Vec::new();
    for path in files {
        let Some((file, bytes)) = is_candidate_gguf(&path) else {
            continue;
        };
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let comps: Vec<String> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
            .collect();
        let repo = if comps.len() >= 3 {
            format!("{}/{}", comps[0], comps[1])
        } else if comps.len() == 2 {
            format!("lmstudio/{}", comps[0])
        } else if let Some(cat) = catalog::find_by_repo_and_file("", &file) {
            cat.repo
        } else {
            "lmstudio/local".to_string()
        };
        let id = derive_model_id(&repo, &file);
        let mmproj_path = path.parent().and_then(find_sibling_mmproj);
        out.push(ImportCandidate {
            id,
            repo,
            file,
            path,
            bytes,
            mmproj_path,
            origin: "lmstudio".into(),
        });
    }
    out
}

fn scan_hf_hub_root(root: &Path) -> Vec<ImportCandidate> {
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut repo_dirs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    repo_dirs.sort();

    let mut out = Vec::new();
    for repo_dir in repo_dirs {
        let Some(dir_name) = repo_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(rest) = dir_name.strip_prefix("models--") else {
            continue;
        };
        let Some((owner, repo_name)) = rest.split_once("--") else {
            continue;
        };
        if owner.is_empty() || repo_name.is_empty() {
            continue;
        }
        let repo = format!("{owner}/{repo_name}");
        let snapshots_dir = repo_dir.join("snapshots");
        let mut files = Vec::new();
        collect_files_recursive(&snapshots_dir, &mut files, 0);
        for path in files {
            let Some((file, bytes)) = is_candidate_gguf(&path) else {
                continue;
            };
            let id = derive_model_id(&repo, &file);
            let mmproj_path = path.parent().and_then(find_sibling_mmproj);
            out.push(ImportCandidate {
                id,
                repo: repo.clone(),
                file,
                path,
                bytes,
                mmproj_path,
                origin: "hf".into(),
            });
        }
    }
    out
}

fn scan_llama_cache_root(root: &Path) -> Vec<ImportCandidate> {
    let mut files = Vec::new();
    collect_files_recursive(root, &mut files, 0);
    let mut out = Vec::new();
    for path in files {
        let Some((file, bytes)) = is_candidate_gguf(&path) else {
            continue;
        };
        let repo = catalog::find_by_repo_and_file("", &file)
            .map(|c| c.repo)
            .unwrap_or_else(|| "local/llama.cpp".to_string());
        let id = derive_model_id(&repo, &file);
        let mmproj_path = path.parent().and_then(find_sibling_mmproj);
        out.push(ImportCandidate {
            id,
            repo,
            file,
            path,
            bytes,
            mmproj_path,
            origin: "llama.cpp".into(),
        });
    }
    out
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 6 || !dir.is_dir() {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_files_recursive(&p, out, depth + 1);
        } else {
            out.push(p);
        }
    }
}

/// Import one discovered candidate into `<engine dir>/models/<owner>/<repo>/<file>.gguf`
/// using `std::fs::copy`; with `include_mmproj`, its sibling `mmproj-*.gguf` too.
pub fn import_candidate(dir: &EngineDir, candidate: &ImportCandidate, include_mmproj: bool) -> Result<ModelEntry, String> {
    let (owner, repo_name) = candidate
        .repo
        .split_once('/')
        .unwrap_or(("local", candidate.repo.as_str()));
    validate_rel_segment(owner)?;
    validate_rel_segment(repo_name)?;
    validate_rel_segment(&candidate.file)?;

    let rel_path = format!("{owner}/{repo_name}/{}", candidate.file);
    let dest_path = dir.model_path(&rel_path);
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    // Re-importing replaces a copy the engine sealed earlier.
    crate::integrity::unseal(&dest_path)?;
    fs::copy(&candidate.path, &dest_path)
        .map_err(|e| format!("copy {} -> {}: {e}", candidate.path.display(), dest_path.display()))?;
    let bytes = fs::metadata(&dest_path)
        .map(|m| m.len())
        .unwrap_or(candidate.bytes);

    let mut mmproj_rel = None;
    if let Some(mm_src) = candidate.mmproj_path.as_ref().filter(|_| include_mmproj) {
        if let Some(mm_name) = mm_src.file_name().and_then(|n| n.to_str()) {
            validate_rel_segment(mm_name)?;
            let rel_mm = format!("{owner}/{repo_name}/{mm_name}");
            let dest_mm = dir.model_path(&rel_mm);
            crate::integrity::unseal(&dest_mm)?;
            fs::copy(mm_src, &dest_mm)
                .map_err(|e| format!("copy {} -> {}: {e}", mm_src.display(), dest_mm.display()))?;
            mmproj_rel = Some(rel_mm);
        }
    }

    let entry = ModelEntry {
        id: candidate.id.clone(),
        path: rel_path,
        bytes,
        sha256: String::new(),
        source: ModelSource::Import,
        repo: format!("{owner}/{repo_name}"),
        file: candidate.file.clone(),
        mmproj: mmproj_rel,
        added_ms: now_ms(),
    };
    upsert_entry(dir, entry.clone())?;
    record_installed(dir, crate::library::DEFAULT_LIBRARY_ID, &dir.models_dir(), &entry);
    Ok(entry)
}

/// Delete an installed model by `id`: removes its `.gguf` file (and `mmproj` if not
/// shared with another installed model) and removes the entry from `index.json`.
pub fn delete_model(dir: &EngineDir, id: &str) -> Result<ModelEntry, String> {
    let mut list = load_index(dir)?;
    let Some(pos) = list.iter().position(|e| e.id == id) else {
        return Err(format!("model {id:?} is not installed"));
    };
    let removed = list.remove(pos);

    let model_file = dir.model_path(&removed.path);
    if model_file.exists() {
        crate::integrity::unseal(&model_file)?;
        fs::remove_file(&model_file).map_err(|e| format!("{}: {e}", model_file.display()))?;
    }
    let _ = crate::integrity::forget(dir, crate::library::DEFAULT_LIBRARY_ID, &removed.path);
    if let Some(mm_rel) = &removed.mmproj {
        let shared = list.iter().any(|e| e.mmproj.as_deref() == Some(mm_rel.as_str()));
        if !shared {
            let mm_file = dir.model_path(mm_rel);
            if mm_file.exists() {
                let _ = crate::integrity::unseal(&mm_file);
                let _ = fs::remove_file(&mm_file);
            }
            let _ = crate::integrity::forget(dir, crate::library::DEFAULT_LIBRARY_ID, mm_rel);
        }
    }

    save_index(dir, &list)?;
    Ok(removed)
}

/// Compute SHA-256 of an in-memory byte slice as lowercase hex.
pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    crate::hex_encode(&hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    /// Spawn a local HTTP server that honours `Range: bytes=N-` and `/api/models/.../tree/main`.
    fn spawn_range_server(
        repo: &str,
        file_name: &str,
        payload: Vec<u8>,
        sha_override: Option<String>,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let range_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = range_hits.clone();
        let repo = repo.to_string();
        let file_name = file_name.to_string();
        let sha = sha_override.unwrap_or_else(|| sha256_bytes(&payload));

        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
                    continue;
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let mut range_start: Option<usize> = None;
                loop {
                    let mut hdr = String::new();
                    if reader.read_line(&mut hdr).is_err() || hdr.trim().is_empty() {
                        break;
                    }
                    let lower = hdr.to_ascii_lowercase();
                    if let Some(rest) = lower.strip_prefix("range:") {
                        if let Some(b) = rest.trim().strip_prefix("bytes=") {
                            if let Some((start_s, _)) = b.split_once('-') {
                                range_start = start_s.parse::<usize>().ok();
                            }
                        }
                    }
                }

                let mut stream = stream;
                let tree_path = format!("/api/models/{repo}/tree/main");
                let resolve_path = format!("/{repo}/resolve/main/{file_name}");
                if path == tree_path {
                    let body = serde_json::json!([
                        {
                            "path": file_name,
                            "size": payload.len(),
                            "lfs": { "oid": sha, "size": payload.len() }
                        }
                    ])
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if path == resolve_path {
                    if let Some(start) = range_start.filter(|&s| s > 0 && s < payload.len()) {
                        hits_clone.fetch_add(1, Ordering::SeqCst);
                        let slice = &payload[start..];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            start,
                            payload.len() - 1,
                            payload.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(slice);
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&payload);
                    }
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        (format!("http://{addr}"), range_hits)
    }

    #[test]
    fn download_resumes_with_range_verifies_sha256_and_indexes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());

        let payload: Vec<u8> = (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect();
        let expected_sha = sha256_bytes(&payload);
        let (base_url, range_hits) = spawn_range_server(
            "unsloth/Qwen3.5-4B-GGUF",
            "Qwen3.5-4B-UD-Q4_K_XL.gguf",
            payload.clone(),
            None,
        );

        // Pre-populate the first 250,000 bytes into `.part` to simulate an interrupted download.
        let final_dest = dir.model_path("unsloth/Qwen3.5-4B-GGUF/Qwen3.5-4B-UD-Q4_K_XL.gguf");
        fs::create_dir_all(final_dest.parent().unwrap()).unwrap();
        let part_file = dest_part_path(&final_dest);
        fs::write(&part_file, &payload[..250_000]).unwrap();

        let cancel = AtomicBool::new(false);
        let progresses = std::sync::Mutex::new(Vec::new());
        let entry = pull_model(
            &dir,
            "Qwen3.5-4B:UD-Q4_K_XL",
            &base_url,
            true,
            &cancel,
            &|done, total| {
                progresses.lock().unwrap().push((done, total));
            },
        )
        .unwrap();

        assert_eq!(range_hits.load(Ordering::SeqCst), 1, "must resume using HTTP Range");
        assert!(!part_file.exists(), ".part file renamed on completion");
        assert_eq!(fs::read(&final_dest).unwrap(), payload);
        assert_eq!(entry.id, "Qwen3.5-4B:UD-Q4_K_XL");
        assert_eq!(entry.bytes, payload.len() as u64);
        assert_eq!(entry.sha256, expected_sha);
        assert_eq!(entry.source, ModelSource::Hf);

        let prog = progresses.into_inner().unwrap();
        assert_eq!(prog.first().unwrap().0, 250_000);
        assert_eq!(prog.last().unwrap(), &(payload.len() as u64, payload.len() as u64));

        let indexed = load_index(&dir).unwrap();
        assert_eq!(indexed.len(), 1);
        assert_eq!(indexed[0], entry);
    }

    #[test]
    fn pulled_weights_are_recorded_sealed_and_replaceable() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let payload: Vec<u8> = (0..50_000u32).flat_map(|i| i.to_le_bytes()).collect();
        let (base_url, _) = spawn_range_server("unsloth/Qwen3.5-4B-GGUF", "Qwen3.5-4B-UD-Q4_K_XL.gguf", payload.clone(), None);
        let cancel = AtomicBool::new(false);
        let entry = pull_model(&dir, "Qwen3.5-4B:UD-Q4_K_XL", &base_url, false, &cancel, &|_, _| {}).unwrap();
        let path = dir.model_path(&entry.path);
        assert!(fs::metadata(&path).unwrap().permissions().readonly(), "verified weights are read-only");
        let rec = crate::integrity::records(&dir).unwrap().into_iter().find(|r| r.rel == entry.path).unwrap();
        assert_eq!(rec.sha256, sha256_bytes(&payload));
        assert!(rec.sealed);
        // The engine itself may still replace its sealed copy.
        pull_model(&dir, "Qwen3.5-4B:UD-Q4_K_XL", &base_url, false, &cancel, &|_, _| {}).unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
    }

    #[test]
    fn checksum_mismatch_deletes_part_and_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let payload = b"corrupted-model-bytes".repeat(1024);
        let (base_url, _) = spawn_range_server(
            "unsloth/Qwen3-4B-Instruct-2507-GGUF",
            "Qwen3-4B-Instruct-2507-UD-Q4_K_XL.gguf",
            payload,
            Some("0000000000000000000000000000000000000000000000000000000000000000".into()),
        );

        let cancel = AtomicBool::new(false);
        let res = pull_model(
            &dir,
            "Qwen3-4B-Instruct-2507:UD-Q4_K_XL",
            &base_url,
            false,
            &cancel,
            &|_, _| {},
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("SHA-256 mismatch"));

        let dest = dir.model_path(
            "unsloth/Qwen3-4B-Instruct-2507-GGUF/Qwen3-4B-Instruct-2507-UD-Q4_K_XL.gguf",
        );
        assert!(!dest.exists());
        assert!(!dest_part_path(&dest).exists());
    }

    #[test]
    fn import_scans_lmstudio_and_hf_cache_layouts_copies_and_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        let engine_dir = EngineDir::new(tmp.path().join("engine"));
        let lm_root = tmp.path().join("lmstudio");
        let hf_root = tmp.path().join("hf_hub");

        // 1. LM Studio layout: `<publisher>/<repo>/<file>.gguf` + sibling `mmproj-F16.gguf` + small file to skip.
        let lm_repo = lm_root.join("unsloth/Qwen3.5-4B-GGUF");
        fs::create_dir_all(&lm_repo).unwrap();
        let lm_model = lm_repo.join("Qwen3.5-4B-UD-Q4_K_XL.gguf");
        {
            let f = File::create(&lm_model).unwrap();
            f.set_len(MIN_IMPORT_BYTES + 4096).unwrap();
        }
        let lm_mmproj = lm_repo.join("mmproj-F16.gguf");
        fs::write(&lm_mmproj, b"projector-weights").unwrap();
        let lm_small = lm_repo.join("tiny-under-50mb.gguf");
        fs::write(&lm_small, b"too small").unwrap();

        // 2. Hugging Face cache layout: `models--<owner>--<repo>/snapshots/<rev>/<file>.gguf`.
        let hf_snap = hf_root
            .join("models--unsloth--Qwen3-Coder-30B-A3B-Instruct-GGUF/snapshots/abc123def");
        fs::create_dir_all(&hf_snap).unwrap();
        let hf_model = hf_snap.join("Qwen3-Coder-30B-A3B-Instruct-UD-Q4_K_XL.gguf");
        {
            let f = File::create(&hf_model).unwrap();
            f.set_len(MIN_IMPORT_BYTES + 8192).unwrap();
        }

        let roots = ScanRoots {
            lmstudio: Some(lm_root),
            hf_hub: Some(hf_root),
            llama_cache: None,
        };
        let found = scan_imports(&roots);
        assert_eq!(found.len(), 2);

        let c_qwen4b = found.iter().find(|c| c.id == "Qwen3.5-4B:UD-Q4_K_XL").unwrap();
        assert_eq!(c_qwen4b.repo, "unsloth/Qwen3.5-4B-GGUF");
        assert!(c_qwen4b.mmproj_path.is_some());

        let c_coder = found
            .iter()
            .find(|c| c.id == "Qwen3-Coder-30B-A3B:UD-Q4_K_XL")
            .unwrap();
        assert_eq!(c_coder.repo, "unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF");
        assert!(c_coder.mmproj_path.is_none());

        // Import both into the store.
        let e1 = import_candidate(&engine_dir, c_qwen4b, true).unwrap();
        let e2 = import_candidate(&engine_dir, c_coder, true).unwrap();
        assert_eq!(e1.source, ModelSource::Import);
        assert_eq!(
            e1.mmproj.as_deref(),
            Some("unsloth/Qwen3.5-4B-GGUF/mmproj-F16.gguf")
        );
        assert!(engine_dir.model_path(&e1.path).is_file());
        assert!(engine_dir.model_path(e1.mmproj.as_ref().unwrap()).is_file());
        assert!(engine_dir.model_path(&e2.path).is_file());

        // Delete the first model and verify its files and index entry are gone.
        delete_model(&engine_dir, &e1.id).unwrap();
        assert!(!engine_dir.model_path(&e1.path).exists());
        assert!(!engine_dir.model_path(e1.mmproj.as_ref().unwrap()).exists());
        let remaining = load_index(&engine_dir).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, e2.id);
    }
}
