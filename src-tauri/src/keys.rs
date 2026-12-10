//! Keys, signing, encryption and code-protected sharing (ADR 0028): Tauri
//! commands, the commit-signing socket and the `ssh-keygen` shim git calls,
//! the protection report, and share sessions (`share:event`).

use super::{err, resolve, AppState, CmdResult};
use crate::remote::RemoteState;
use base64::Engine as _;
use mn_keys::contacts::{Contact, Contacts};
use mn_keys::sign::{self, Signer, Verdict};
use mn_keys::{crypt, manifest, scan, words};
use mn_transfer::share;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

const NS_SHARE: &str = "mn-share";

/// Per user, per project: which vault key signs it and whether commits are signed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectKeys {
    pub key_id: Option<String>,
    pub principal: String,
    pub sign_commits: bool,
}

struct ShareCtl {
    cancel: CancellationToken,
    answer: Option<tokio::sync::oneshot::Sender<bool>>,
}

pub struct KeysState {
    dir: PathBuf,
    contacts: Mutex<Contacts>,
    projects: Mutex<HashMap<String, ProjectKeys>>,
    signing_until: Mutex<Option<Instant>>,
    shares: Mutex<HashMap<u64, ShareCtl>>,
    next: AtomicU64,
}

impl KeysState {
    pub fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join("keys");
        let projects = std::fs::read_to_string(dir.join("projects.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        KeysState {
            contacts: Mutex::new(Contacts::load(&dir.join("contacts.json"))),
            dir,
            projects: Mutex::new(projects),
            signing_until: Mutex::new(None),
            shares: Mutex::default(),
            next: AtomicU64::new(1),
        }
    }

    fn save_projects(&self) -> CmdResult<()> {
        std::fs::create_dir_all(&self.dir).map_err(err)?;
        let tmp = self.dir.join("projects.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&*self.projects.lock().unwrap()).map_err(err)?).map_err(err)?;
        std::fs::rename(&tmp, self.dir.join("projects.json")).map_err(err)
    }

    fn project(&self, root: &Path) -> ProjectKeys {
        self.projects.lock().unwrap().get(&root_key(root)).cloned().unwrap_or_default()
    }

    fn signing_open(&self) -> Option<u64> {
        let g = self.signing_until.lock().unwrap();
        g.and_then(|t| t.checked_duration_since(Instant::now())).map(|d| d.as_secs())
    }

    fn audit(&self, entry: Value) {
        use std::io::Write;
        let _ = std::fs::create_dir_all(&self.dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("audit.jsonl")) {
            let _ = writeln!(f, "{entry}");
        }
    }
}

fn root_key(root: &Path) -> String {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()).to_string_lossy().into_owned()
}

fn project_root(app: &AppHandle) -> CmdResult<PathBuf> {
    app.state::<AppState>().root()
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// The project's allowed signers, then your contacts.
fn trusted(app: &AppHandle, root: &Path) -> Vec<Signer> {
    let mut v = sign::parse_allowed_signers(&std::fs::read_to_string(root.join(mn_keys::ALLOWED_SIGNERS)).unwrap_or_default());
    v.extend(app.state::<KeysState>().contacts.lock().unwrap().signers());
    v
}

fn private_key(app: &AppHandle, id: &str) -> CmdResult<mn_keys::PrivateKey> {
    app.state::<RemoteState>().with_vault(|v| v.private_key(id))
}

/// The project's signing key, from the unlocked vault.
fn project_key(app: &AppHandle, root: &Path) -> CmdResult<mn_keys::PrivateKey> {
    let pk = app.state::<KeysState>().project(root);
    let id = pk.key_id.ok_or("choose a signing key for this project first (Keys → Sign)")?;
    if !app.state::<RemoteState>().vault_unlocked() {
        return Err("unlock the key vault first".into());
    }
    private_key(app, &id)
}

fn git(root: &Path, args: &[&str]) -> CmdResult<String> {
    let out = std::process::Command::new("git").args(args).current_dir(root).stdin(std::process::Stdio::null()).output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_git(root: &Path) -> bool {
    root.join(".git").exists()
}

// ------------------------------------------------------------------ overview and project settings

#[derive(Debug, Clone, Serialize)]
struct KeyView {
    id: String,
    name: String,
    algorithm: String,
    public: String,
    fingerprint: String,
    can_sign: bool,
}

#[tauri::command]
pub fn keys_overview(app: AppHandle) -> CmdResult<Value> {
    let rs = app.state::<RemoteState>();
    let ks = app.state::<KeysState>();
    let keys: Vec<KeyView> = if rs.vault_unlocked() {
        rs.with_vault(|v| v.keys())?
            .into_iter()
            .map(|k| KeyView { can_sign: k.algorithm.contains("ed25519") || k.algorithm.contains("rsa"), id: k.id, name: k.name, algorithm: k.algorithm, public: k.public, fingerprint: k.fingerprint })
            .collect()
    } else {
        vec![]
    };
    let project = project_root(&app).ok().map(|root| {
        let pk = ks.project(&root);
        let signers: Vec<Value> = sign::parse_allowed_signers(&std::fs::read_to_string(root.join(mn_keys::ALLOWED_SIGNERS)).unwrap_or_default())
            .iter()
            .map(|s| json!({ "name": s.name, "fingerprint": sign::fingerprint(&s.key), "namespaces": s.namespaces }))
            .collect();
        let git_on = is_git(&root) && git(&root, &["config", "--local", "--get", "commit.gpgsign"]).is_ok_and(|v| v.trim() == "true") && git(&root, &["config", "--local", "--get", "gpg.format"]).is_ok_and(|v| v.trim() == "ssh");
        let latest = manifest::latest(&root).map(|p| rel(&root, &p));
        json!({ "root": root, "name": root.file_name().map(|n| n.to_string_lossy().into_owned()), "settings": pk, "git": is_git(&root), "git_signing": git_on, "allowed_signers": signers, "latest_snapshot": latest })
    });
    let contacts = ks.contacts.lock().unwrap().list.clone();
    Ok(json!({
        "vault": { "exists": rs.vault_exists(), "unlocked": rs.vault_unlocked() },
        "keys": keys,
        "signing_open_secs": ks.signing_open(),
        "project": project,
        "contacts": contacts,
    }))
}

/// Choose the project's key and name, and turn commit signing on or off.
#[tauri::command]
pub fn keys_project_set(app: AppHandle, key_id: Option<String>, principal: String, sign_commits: bool) -> CmdResult<Value> {
    let root = project_root(&app)?;
    let ks = app.state::<KeysState>();
    let principal = sign::principal(&principal);
    let mut public = None;
    if let Some(id) = &key_id {
        let k = private_key(&app, id).map_err(|e| format!("{e} (unlock the vault to choose a key)"))?;
        // Trust this key for the project: .maker/allowed_signers is shared with the project.
        let path = root.join(mn_keys::ALLOWED_SIGNERS);
        std::fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, sign::upsert_allowed_signer(&text, &principal, &["git", "file"], k.public_key())).map_err(err)?;
        public = Some(sign::key_line(k.public_key()));
    }
    if sign_commits && key_id.is_none() {
        return Err("choose a key before turning on commit signing".into());
    }
    if is_git(&root) {
        set_git_signing(&root, if sign_commits { public.as_deref() } else { None })?;
    } else if sign_commits {
        return Err("this project is not a git repository".into());
    }
    ks.projects.lock().unwrap().insert(root_key(&root), ProjectKeys { key_id, principal, sign_commits });
    ks.save_projects()?;
    keys_overview(app)
}

fn shim_path() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "makers-notebook".into())
}

const GIT_KEYS: &[&str] = &["gpg.format", "user.signingkey", "commit.gpgsign", "tag.gpgsign", "gpg.ssh.allowedSignersFile", "gpg.ssh.program"];

/// Repo-local git config for SSH signing through the app, or remove it (only when it is ours).
fn set_git_signing(root: &Path, key_line: Option<&str>) -> CmdResult<()> {
    match key_line {
        Some(k) => {
            let allowed = root.join(mn_keys::ALLOWED_SIGNERS).display().to_string();
            let program = shim_path();
            for (key, val) in [("gpg.format", "ssh"), ("user.signingkey", &format!("key::{k}")), ("commit.gpgsign", "true"), ("tag.gpgsign", "true"), ("gpg.ssh.allowedSignersFile", &allowed), ("gpg.ssh.program", &program)] {
                git(root, &["config", "--local", key, val])?;
            }
        }
        None => {
            let ours = git(root, &["config", "--local", "--get", "gpg.ssh.program"]).is_ok_and(|p| p.contains("makers-notebook") || p.trim() == shim_path());
            if ours {
                for key in GIT_KEYS {
                    let _ = git(root, &["config", "--local", "--unset", key]);
                }
            }
        }
    }
    Ok(())
}

/// Keep `gpg.ssh.program` pointing at this binary after an upgrade moved it.
pub fn refresh_git_program(app: &AppHandle) {
    let Ok(root) = project_root(app) else { return };
    if !app.state::<KeysState>().project(&root).sign_commits || !is_git(&root) {
        return;
    }
    if let Ok(p) = git(&root, &["config", "--local", "--get", "gpg.ssh.program"]) {
        if p.contains("makers-notebook") && p.trim() != shim_path() {
            let _ = git(&root, &["config", "--local", "gpg.ssh.program", &shim_path()]);
        }
    }
}

#[tauri::command]
pub fn keys_signing_unlock(app: AppHandle, hours: f64) -> CmdResult<u64> {
    if !app.state::<RemoteState>().vault_unlocked() {
        return Err("unlock the key vault first".into());
    }
    let secs = (hours.clamp(0.05, 24.0) * 3600.0) as u64;
    *app.state::<KeysState>().signing_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(secs));
    Ok(secs)
}

#[tauri::command]
pub fn keys_signing_lock(app: AppHandle) {
    *app.state::<KeysState>().signing_until.lock().unwrap() = None;
}

// ------------------------------------------------------------------ sign and verify

#[tauri::command]
pub async fn keys_sign_release(app: AppHandle, paths: Vec<String>) -> CmdResult<Value> {
    let root = project_root(&app)?;
    let key = project_key(&app, &root)?;
    let files: Vec<PathBuf> = paths.iter().map(|p| resolve(&root, p)).collect::<CmdResult<_>>()?;
    let r = tauri::async_runtime::spawn_blocking(move || sign::sign_release(&key, &files)).await.map_err(err)??;
    app.state::<KeysState>().audit(json!({ "t": mn_keys::utc(mn_keys::now()), "ns": "file", "what": "release", "files": paths, "project": root }));
    Ok(json!({ "sigs": r.sigs.iter().map(|p| rel(&root, p)).collect::<Vec<_>>(), "sums": rel(&root, &r.sums), "sums_sig": rel(&root, &r.sums_sig) }))
}

#[tauri::command]
pub async fn keys_verify(app: AppHandle, paths: Vec<String>) -> CmdResult<Vec<Value>> {
    let root = project_root(&app)?;
    let trusted = trusted(&app, &root);
    let files: Vec<(String, PathBuf)> = paths.iter().map(|p| resolve(&root, p).map(|f| (p.clone(), f))).collect::<CmdResult<_>>()?;
    tauri::async_runtime::spawn_blocking(move || {
        files
            .into_iter()
            .map(|(name, f)| {
                let fname = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                // A .sig selected by itself means its file.
                let f = if fname.ends_with(".sig") { f.with_file_name(fname.trim_end_matches(".sig")) } else { f };
                let fname = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if fname == sign::SUMS {
                    return match sign::verify_sums(&f, &trusted) {
                        Ok((v, checks)) => json!({ "path": name, "kind": "sums", "verdict": v, "files": checks }),
                        Err(e) => json!({ "path": name, "kind": "sums", "verdict": Verdict::Invalid { reason: e } }),
                    };
                }
                if fname.ends_with(".manifest") {
                    return match manifest::verify_snapshot(&root, &f, &trusted) {
                        Ok(c) => json!({ "path": name, "kind": "snapshot", "verdict": c.verdict, "diff": c.diff, "created": c.created }),
                        Err(e) => json!({ "path": name, "kind": "snapshot", "verdict": Verdict::Invalid { reason: e } }),
                    };
                }
                json!({ "path": name, "kind": "file", "verdict": sign::verify_file(&f, sign::NS_FILE, &trusted) })
            })
            .collect()
    })
    .await
    .map_err(err)
}

#[tauri::command]
pub async fn keys_snapshot_sign(app: AppHandle) -> CmdResult<Value> {
    let root = project_root(&app)?;
    let key = project_key(&app, &root)?;
    let now = mn_keys::now();
    let r2 = root.clone();
    let (path, n) = tauri::async_runtime::spawn_blocking(move || manifest::sign_snapshot(&key, &r2, &mn_keys::utc(now), &mn_keys::stamp(now))).await.map_err(err)??;
    app.state::<KeysState>().audit(json!({ "t": mn_keys::utc(now), "ns": "file", "what": "snapshot", "files": n, "project": root }));
    Ok(json!({ "manifest": rel(&root, &path), "files": n }))
}

#[tauri::command]
pub async fn keys_snapshot_verify(app: AppHandle, path: Option<String>) -> CmdResult<Value> {
    let root = project_root(&app)?;
    let m = match path {
        Some(p) => resolve(&root, &p)?,
        None => manifest::latest(&root).ok_or("no signed snapshot yet: sign one first")?,
    };
    let trusted = trusted(&app, &root);
    let c = tauri::async_runtime::spawn_blocking(move || manifest::verify_snapshot(&root, &m, &trusted)).await.map_err(err)??;
    serde_json::to_value(c).map_err(err)
}

/// The last commits with git's own signature check (G good, U good but untrusted, B bad, N none, E can't check).
#[tauri::command]
pub fn keys_git_log(app: AppHandle, n: Option<u32>) -> CmdResult<Vec<Value>> {
    let root = project_root(&app)?;
    if !is_git(&root) {
        return Ok(vec![]);
    }
    let n = n.unwrap_or(20).clamp(1, 200).to_string();
    let out = git(&root, &["log", "-n", &n, "--format=%h%x09%G?%x09%GS%x09%GK%x09%an%x09%s"]).unwrap_or_default();
    Ok(out
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.splitn(6, '\t').collect();
            (p.len() == 6).then(|| json!({ "id": p[0], "status": p[1], "signer": p[2], "key": p[3], "author": p[4], "subject": p[5] }))
        })
        .collect())
}

// ------------------------------------------------------------------ contacts

#[tauri::command]
pub fn contacts_add(app: AppHandle, name: String, key: String) -> CmdResult<Contact> {
    let ks = app.state::<KeysState>();
    let mut c = ks.contacts.lock().unwrap();
    let r = c.add(&name, &key, mn_keys::now())?;
    c.save()?;
    Ok(r)
}

#[tauri::command]
pub fn contacts_remove(app: AppHandle, id: String) -> CmdResult<()> {
    let ks = app.state::<KeysState>();
    let mut c = ks.contacts.lock().unwrap();
    c.remove(&id);
    c.save()
}

#[tauri::command]
pub fn contacts_verify(app: AppHandle, id: String, verified: bool) -> CmdResult<()> {
    let ks = app.state::<KeysState>();
    let mut c = ks.contacts.lock().unwrap();
    c.set_verified(&id, verified)?;
    c.save()
}

/// Trust a contact (or your own key) for this project's signatures.
#[tauri::command]
pub fn keys_trust(app: AppHandle, name: String, key: String, trusted: bool) -> CmdResult<()> {
    let root = project_root(&app)?;
    let pk = sign::parse_key(&key)?;
    let path = root.join(mn_keys::ALLOWED_SIGNERS);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let new = if trusted { sign::upsert_allowed_signer(&text, &name, &["git", "file"], &pk) } else { sign::remove_allowed_signer(&text, &pk) };
    std::fs::write(&path, new).map_err(err)
}

// ------------------------------------------------------------------ encrypt for people

fn free_name(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|i| p.with_file_name(format!("{stem} ({i}){ext}"))).find(|q| !q.exists()).unwrap()
}

#[tauri::command]
pub async fn keys_encrypt(app: AppHandle, paths: Vec<String>, contacts: Vec<String>, me: bool, armor: bool) -> CmdResult<Vec<String>> {
    let root = project_root(&app)?;
    let mut recipients: Vec<String> = {
        let ks = app.state::<KeysState>();
        let c = ks.contacts.lock().unwrap();
        contacts.iter().map(|id| c.list.iter().find(|x| &x.id == id).map(|x| x.key.clone()).ok_or_else(|| format!("unknown contact {id}"))).collect::<CmdResult<_>>()?
    };
    if me {
        let k = project_key(&app, &root).map_err(|e| format!("to include yourself: {e}"))?;
        recipients.push(sign::key_line(k.public_key()));
    }
    let files: Vec<PathBuf> = paths.iter().map(|p| resolve(&root, p)).collect::<CmdResult<_>>()?;
    let r2 = root.clone();
    tauri::async_runtime::spawn_blocking(move || {
        files
            .iter()
            .map(|f| {
                let data = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
                let out = crypt::encrypt(&recipients, &data, armor)?;
                let mut name = f.as_os_str().to_os_string();
                name.push(".age");
                let dest = free_name(&PathBuf::from(name));
                std::fs::write(&dest, out).map_err(err)?;
                Ok(rel(&r2, &dest))
            })
            .collect::<CmdResult<Vec<_>>>()
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn keys_decrypt(app: AppHandle, paths: Vec<String>) -> CmdResult<Vec<String>> {
    let root = project_root(&app)?;
    let rs = app.state::<RemoteState>();
    if !rs.vault_unlocked() {
        return Err("unlock the key vault first".into());
    }
    let ids: Vec<mn_keys::Zeroizing<String>> = rs.with_vault(|v| {
        let mut out = Vec::new();
        for k in v.keys()? {
            if let Ok(p) = v.private_key(&k.id) {
                if let Ok(pem) = p.to_openssh(mn_keys::LineEnding::LF) {
                    out.push(mn_keys::Zeroizing::new(pem.to_string()));
                }
            }
        }
        Ok(out)
    })?;
    let files: Vec<PathBuf> = paths.iter().map(|p| resolve(&root, p)).collect::<CmdResult<_>>()?;
    let r2 = root.clone();
    tauri::async_runtime::spawn_blocking(move || {
        files
            .iter()
            .map(|f| {
                let data = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
                let plain = crypt::decrypt(&ids, &data)?;
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let base = name.strip_suffix(".age").map(str::to_string).unwrap_or_else(|| format!("{name}.decrypted"));
                let dest = free_name(&f.with_file_name(base));
                std::fs::write(&dest, plain).map_err(err)?;
                Ok(rel(&r2, &dest))
            })
            .collect::<CmdResult<Vec<_>>>()
    })
    .await
    .map_err(err)?
}

// ------------------------------------------------------------------ protection status

#[derive(Debug, Clone, Serialize)]
struct Line {
    area: &'static str,
    /// ok | warn | bad | info
    level: &'static str,
    title: String,
    detail: String,
}

fn line(area: &'static str, level: &'static str, title: impl Into<String>, detail: impl Into<String>) -> Line {
    Line { area, level, title: title.into(), detail: detail.into() }
}

#[tauri::command]
pub async fn keys_status(app: AppHandle) -> CmdResult<Value> {
    let root = project_root(&app)?;
    let st = app.state::<AppState>();
    let data_dir = st.data_dir.clone();
    let mut lines = Vec::new();
    // Storage
    match crate::workspace::inside(&root) {
        Some(m) => {
            lines.push(line("storage", "ok", "In an encrypted workspace", format!("LUKS2 image mounted at {}; history and snapshots stay inside it.", m.display())));
        }
        None => {
            lines.push(line("storage", "warn", "Plain folder on this disk", "Anyone with the disk can read the project. Move it into an encrypted workspace (Vault) to protect it at rest."));
            lines.push(line("storage", "info", "Local history is outside the project", format!("Copies of changed files are kept in {} (not encrypted).", data_dir.join("history").display())));
        }
    }
    if let Some((server, token)) = crate::sync::relay_target(&st) {
        let tls = server.starts_with("https://");
        lines.push(line("storage", if tls { "info" } else { "bad" }, format!("Synced with {server}"), if tls { "Over HTTPS. The server keeps plain copies of synced files, so trust it like this disk." } else { "Over plain HTTP: files cross the network unencrypted. Use https://." }));
        if token.is_none() {
            lines.push(line("share", "info", "No device token for the server", "Shares can't go through your server until a token is saved in Settings → Sync."));
        }
    }
    // Keys
    let rs = app.state::<RemoteState>();
    if !rs.vault_exists() {
        lines.push(line("keys", "warn", "No key vault yet", "Create one in Keys to sign, decrypt and share."));
    } else {
        lines.push(line("keys", if rs.vault_unlocked() { "info" } else { "ok" }, if rs.vault_unlocked() { "Key vault unlocked" } else { "Key vault locked" }, "Keys are sealed with AES-256-GCM under an Argon2id key from your passphrase."));
        if crate::keychain::get("keyvault").is_some() {
            lines.push(line("keys", "info", "Vault passphrase remembered in the OS keychain", "Anyone logged in as you can unlock the vault without typing it."));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let open = scan::unencrypted_ssh_keys(&Path::new(&home).join(".ssh"));
        if !open.is_empty() {
            lines.push(line("keys", "warn", format!("{} SSH key(s) in ~/.ssh have no passphrase", open.len()), format!("{}: anyone who copies them can use them. Import them into the vault, or add a passphrase with ssh-keygen -p.", open.join(", "))));
        }
    }
    // Signing
    let ks = app.state::<KeysState>();
    let pk = ks.project(&root);
    let signers = sign::parse_allowed_signers(&std::fs::read_to_string(root.join(mn_keys::ALLOWED_SIGNERS)).unwrap_or_default());
    match (&pk.key_id, pk.sign_commits) {
        (Some(_), true) => lines.push(line("signing", "ok", "Commits and tags are signed", "git signs through Maker's Notebook while signing is unlocked.")),
        (Some(_), false) => lines.push(line("signing", "info", "A signing key is chosen; commit signing is off", "Turn it on in Keys → Sign.")),
        (None, _) => lines.push(line("signing", "warn", "Nothing is signed", "Choose a signing key so others can check your commits, releases and snapshots.")),
    }
    if signers.is_empty() {
        lines.push(line("signing", "info", "No allowed signers", ".maker/allowed_signers lists who may sign this project; it is created when you choose a key."));
    }
    match manifest::latest(&root) {
        Some(m) => lines.push(line("signing", "info", "Latest signed snapshot", rel(&root, &m))),
        None => lines.push(line("signing", "info", "No signed snapshot", "Sign one to be able to prove later exactly what the project contained.")),
    }
    if is_git(&root) {
        if let Ok(remotes) = git(&root, &["remote", "-v"]) {
            for l in remotes.lines().filter(|l| l.ends_with("(push)")) {
                let url = l.split_whitespace().nth(1).unwrap_or("");
                if url.starts_with("http://") || url.starts_with("git://") {
                    lines.push(line("storage", "bad", "A git remote has no encryption", format!("{url}: pushes cross the network in plain text.")));
                }
            }
        }
    }
    // Secrets
    let r2 = root.clone();
    let findings = tauri::async_runtime::spawn_blocking(move || scan::scan_project(&r2)).await.map_err(err)?;
    if findings.is_empty() {
        lines.push(line("secrets", "ok", "No plain-text secrets found", "Checked for private keys, API tokens, passwords in code and .env files."));
    } else {
        let tracked = findings.iter().filter(|f| f.tracked).count();
        lines.push(line(
            "secrets",
            if tracked > 0 { "bad" } else { "warn" },
            format!("{} possible secret(s) in project files", findings.len()),
            if tracked > 0 { format!("{tracked} in files git tracks: they are (or will be) in the history. Move them to an encrypted file or the vault.") } else { "Not in git, but readable by anything that reads the folder.".into() },
        ));
    }
    Ok(json!({ "lines": lines, "secrets": findings }))
}

// ------------------------------------------------------------------ commit-signing socket and shim

fn socket_path() -> PathBuf {
    // XDG_RUNTIME_DIR is per user and 0700; otherwise a per-user folder in /tmp (made 0700 below).
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("makers-notebook-{}", whoami())));
    base.join("makers-notebook").join("sign.sock")
}

#[derive(Deserialize)]
struct SignReq {
    ns: String,
    key: String,
    data: String,
}

/// Listen for `ssh-keygen -Y sign` requests from the shim (git).
#[cfg(unix)]
pub fn start_sign_socket(app: &AppHandle) {
    let path = socket_path();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let dir = path.parent().unwrap().to_path_buf();
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        // Another instance may own the socket (an upgrade handoff): only replace a dead one.
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&path);
        let Ok(listener) = tokio::net::UnixListener::bind(&path) else { return };
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let app = app.clone();
            tauri::async_runtime::spawn(async move { serve_sign(app, stream).await });
        }
    });
}

#[cfg(unix)]
async fn serve_sign(app: AppHandle, stream: tokio::net::UnixStream) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let pid = stream.peer_cred().ok().and_then(|c| c.pid());
    let cwd = pid.and_then(|p| std::fs::read_link(format!("/proc/{p}/cwd")).ok());
    let (r, mut w) = stream.into_split();
    let mut line = String::new();
    let mut reader = BufReader::new(r.take(16 << 20));
    if reader.read_line(&mut line).await.is_err() {
        return;
    }
    let reply = match serde_json::from_str::<SignReq>(&line) {
        Ok(req) => sign_for(&app, cwd.as_deref(), &req),
        Err(_) => Err("bad request".to_string()),
    };
    let msg = match reply {
        Ok(sig) => json!({ "sig": sig }),
        Err(e) => json!({ "error": e }),
    };
    let _ = w.write_all(format!("{msg}\n").as_bytes()).await;
}

fn sign_for(app: &AppHandle, cwd: Option<&Path>, req: &SignReq) -> Result<String, String> {
    if req.ns != sign::NS_GIT {
        return Err(format!("Maker's Notebook only signs git objects this way (asked for \"{}\")", req.ns));
    }
    let ks = app.state::<KeysState>();
    if ks.signing_open().is_none() {
        return Err("signing is locked: open Maker's Notebook → Keys and unlock signing".into());
    }
    let cwd = cwd.ok_or("could not tell which folder is asking")?;
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let (root, pk) = {
        let g = ks.projects.lock().unwrap();
        g.iter().filter(|(r, p)| p.sign_commits && cwd.starts_with(r.as_str())).max_by_key(|(r, _)| r.len()).map(|(r, p)| (PathBuf::from(r), p.clone())).ok_or("commit signing is not on for this folder in Maker's Notebook")?
    };
    let id = pk.key_id.ok_or("no signing key chosen for this project")?;
    if !app.state::<RemoteState>().vault_unlocked() {
        return Err("the key vault is locked".into());
    }
    let key = private_key(app, &id)?;
    let asked = sign::parse_key(&req.key)?;
    if asked.key_data() != key.public_key().key_data() {
        return Err("git asked for a different key than this project's signing key".into());
    }
    let data = base64::engine::general_purpose::STANDARD.decode(&req.data).map_err(|_| "bad data".to_string())?;
    let sig = sign::sign_bytes(&key, sign::NS_GIT, &data)?;
    let fp = sign::fingerprint(key.public_key());
    ks.audit(json!({ "t": mn_keys::utc(mn_keys::now()), "ns": "git", "project": root, "cwd": cwd, "key": fp, "bytes": data.len() }));
    let _ = app.emit("keys:signed", json!({ "project": root.file_name().map(|n| n.to_string_lossy().into_owned()), "fingerprint": fp }));
    Ok(sig)
}

/// The real `ssh-keygen` on PATH (not this binary).
fn real_ssh_keygen() -> Option<PathBuf> {
    let me = std::env::current_exe().ok().and_then(|p| std::fs::canonicalize(p).ok());
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("ssh-keygen")).find(|p| p.is_file() && std::fs::canonicalize(p).ok() != me)
}

/// Run as `gpg.ssh.program`: git calls this binary with `ssh-keygen` arguments.
/// `-Y sign` goes to the running app; every other use goes to the real ssh-keygen.
pub fn ssh_keygen_shim(args: &[String]) -> i32 {
    let is_sign = args.first().map(String::as_str) == Some("-Y") && args.get(1).map(String::as_str) == Some("sign");
    if !is_sign {
        let Some(real) = real_ssh_keygen() else {
            eprintln!("ssh-keygen is not installed");
            return 1;
        };
        return std::process::Command::new(real).args(args).status().ok().and_then(|s| s.code()).unwrap_or(1);
    }
    match shim_sign(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Maker's Notebook: {e}");
            1
        }
    }
}

#[cfg(not(unix))]
fn shim_sign(_args: &[String]) -> Result<(), String> {
    Err("commit signing through the app needs Linux or macOS".into())
}

#[cfg(unix)]
fn shim_sign(args: &[String]) -> Result<(), String> {
    use std::io::{BufRead, Write};
    let (mut ns, mut keyfile, mut file) = (None, None, None);
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "-n" => {
                ns = args.get(i + 1).cloned();
                i += 1;
            }
            "-f" => {
                keyfile = args.get(i + 1).cloned();
                i += 1;
            }
            "-U" => {}
            "-O" => i += 1,
            a if !a.starts_with('-') => file = Some(a.to_string()),
            _ => {}
        }
        i += 1;
    }
    let (ns, keyfile, file) = (ns.ok_or("missing -n")?, keyfile.ok_or("missing -f")?, file.ok_or("signing from stdin is not supported")?);
    let key = std::fs::read_to_string(&keyfile).map_err(|e| format!("{keyfile}: {e}"))?;
    let key = key.lines().find(|l| l.starts_with("ssh-") || l.starts_with("ecdsa-") || l.starts_with("sk-")).ok_or("the signing key must be a public key (Maker's Notebook keeps the private half in its vault)")?.to_string();
    let data = std::fs::read(&file).map_err(|e| format!("{file}: {e}"))?;
    let mut s = std::os::unix::net::UnixStream::connect(socket_path()).map_err(|_| "Maker's Notebook is not running: start it and unlock signing in Keys".to_string())?;
    let req = json!({ "ns": ns, "key": key, "data": base64::engine::general_purpose::STANDARD.encode(&data) });
    s.write_all(format!("{req}\n").as_bytes()).map_err(err)?;
    let mut reply = String::new();
    std::io::BufReader::new(s).read_line(&mut reply).map_err(err)?;
    let v: Value = serde_json::from_str(&reply).map_err(|_| "no answer from Maker's Notebook".to_string())?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(e.to_string());
    }
    let sig = v.get("sig").and_then(|s| s.as_str()).ok_or("no signature in the answer")?;
    std::fs::write(format!("{file}.sig"), sig).map_err(err)?;
    Ok(())
}

// ------------------------------------------------------------------ code-protected sharing

fn share_event(app: &AppHandle, id: u64, kind: &str, data: Value) {
    let mut v = json!({ "id": id, "kind": kind });
    if let (Some(o), Value::Object(d)) = (v.as_object_mut(), data) {
        o.extend(d);
    }
    let _ = app.emit("share:event", v);
}

fn relay(app: &AppHandle, want: bool) -> Option<share::Relay> {
    if !want {
        return None;
    }
    crate::sync::relay_target(&app.state::<AppState>()).map(|(base, token)| share::Relay { base, token })
}

#[tauri::command]
pub fn share_send(app: AppHandle, paths: Vec<String>, lan: bool, via_server: bool) -> CmdResult<Value> {
    let root = project_root(&app)?;
    let files: Vec<PathBuf> = paths.iter().map(|p| resolve(&root, p)).collect::<CmdResult<_>>()?;
    if files.iter().any(|f| !f.is_file()) {
        return Err("share files, not folders (zip a folder first)".into());
    }
    let relay = relay(&app, via_server);
    if via_server && relay.is_none() {
        return Err("set up sync with your server first (Settings → Sync): shares through it use the same server and token".into());
    }
    if !lan && relay.is_none() {
        return Err("choose the local network, your server, or both".into());
    }
    let code = words::new_code();
    let (nameplate, code) = words::parse(&code)?;
    let ks = app.state::<KeysState>();
    let id = ks.next.fetch_add(1, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    ks.shares.lock().unwrap().insert(id, ShareCtl { cancel: cancel.clone(), answer: None });
    // Sign the offer with the project key when the vault is open.
    let signer = project_key(&app, &root).ok();
    let my_name = ks.project(&root).principal;
    let my_name = if my_name.is_empty() { whoami() } else { my_name };
    let app2 = app.clone();
    let code2 = code.clone();
    tauri::async_runtime::spawn(async move {
        let status = |s: &str| share_event(&app2, id, "status", json!({ "status": s }));
        let sign = |b: &[u8]| signer.as_ref().and_then(|k| sign::sign_bytes(k, NS_SHARE, b).ok().map(|sig| share::OfferSig { key: sign::key_line(k.public_key()), sig }));
        let progress = |done: u64, total: Option<u64>| share_event(&app2, id, "progress", json!({ "done": done, "total": total }));
        let opts = share::SendOptions { code: &code2, nameplate, my_name: &my_name, lan, relay, sign_offer: Some(&sign), status: &status, listen: None };
        match share::send(opts, &files, &cancel, &progress).await {
            Ok(r) => share_event(&app2, id, "done", json!({ "accepted": r.accepted, "saved": r.saved, "via": r.via })),
            Err(e) => share_event(&app2, id, "error", json!({ "error": e.to_string() })),
        }
        app2.state::<KeysState>().shares.lock().unwrap().remove(&id);
    });
    Ok(json!({ "id": id, "code": code }))
}

fn whoami() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "someone".into())
}

#[tauri::command]
pub fn share_receive(app: AppHandle, code: String, via_server: bool) -> CmdResult<u64> {
    let root = project_root(&app)?;
    let (nameplate, code) = words::parse(&code)?;
    let ks = app.state::<KeysState>();
    let id = ks.next.fetch_add(1, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    ks.shares.lock().unwrap().insert(id, ShareCtl { cancel: cancel.clone(), answer: None });
    let relay = relay(&app, via_server);
    let trusted = trusted(&app, &root);
    let inbox = root.join("shared");
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let status = |s: &str| share_event(&app2, id, "status", json!({ "status": s }));
        let progress = |done: u64, total: Option<u64>| share_event(&app2, id, "progress", json!({ "done": done, "total": total }));
        let decide = |offer: share::IncomingShare| {
            let app3 = app2.clone();
            let verdict = match &offer.signed_by {
                Some(s) => sign::check_bytes(&s.sig, &share::offer_bytes(&offer.files), NS_SHARE, &trusted),
                None => Verdict::Unsigned,
            };
            async move {
                let (tx, rx) = tokio::sync::oneshot::channel();
                if let Some(c) = app3.state::<KeysState>().shares.lock().unwrap().get_mut(&id) {
                    c.answer = Some(tx);
                }
                share_event(&app3, id, "offer", json!({ "from": offer.from, "files": offer.files, "total": offer.total, "via": offer.via, "verdict": verdict }));
                rx.await.unwrap_or(false)
            }
        };
        let opts = share::ReceiveOptions { code: &code, nameplate, relay, status: &status, connect: None };
        match share::receive(opts, &inbox, decide, &cancel, &progress).await {
            Ok(saved) => share_event(&app2, id, "done", json!({ "accepted": !saved.is_empty(), "saved": saved.iter().map(|p| rel(&root, p)).collect::<Vec<_>>() })),
            Err(e) => share_event(&app2, id, "error", json!({ "error": e.to_string() })),
        }
        app2.state::<KeysState>().shares.lock().unwrap().remove(&id);
    });
    Ok(id)
}

#[tauri::command]
pub fn share_answer(app: AppHandle, id: u64, accept: bool) {
    if let Some(tx) = app.state::<KeysState>().shares.lock().unwrap().get_mut(&id).and_then(|c| c.answer.take()) {
        let _ = tx.send(accept);
    }
}

#[tauri::command]
pub fn share_cancel(app: AppHandle, id: u64) {
    let ks = app.state::<KeysState>();
    let mut g = ks.shares.lock().unwrap();
    if let Some(c) = g.get_mut(&id) {
        c.cancel.cancel();
        if let Some(tx) = c.answer.take() {
            let _ = tx.send(false);
        }
    }
}

/// Cancel open shares on exit.
pub fn on_exit(app: &AppHandle) {
    if let Some(ks) = app.try_state::<KeysState>() {
        for c in ks.shares.lock().unwrap().values() {
            c.cancel.cancel();
        }
        *ks.signing_until.lock().unwrap() = None;
    }
}

/// The last signatures made through the socket or the Keys column.
#[tauri::command]
pub fn keys_audit(app: AppHandle) -> Vec<Value> {
    let text = std::fs::read_to_string(app.state::<KeysState>().dir.join("audit.jsonl")).unwrap_or_default();
    let mut v: Vec<Value> = text.lines().rev().take(50).filter_map(|l| serde_json::from_str(l).ok()).collect();
    v.reverse();
    v
}
