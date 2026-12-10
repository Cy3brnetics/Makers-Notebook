//! Phase 6 Remote Lab and Key Vault commands.
//!
//! Host profiles, known hosts and the vault are per user (app data dir),
//! not per project. Transfers read and write local files inside the open
//! project only.

use super::{err, resolve, AppState, CmdResult};
use base64::Engine as _;
use mn_keyvault::{KeyInfo, KeyKind, Vault};
use mn_remote::{Auth, Client, Conflict, Forward, HostProfile, KnownHosts, RemoteError, Sftp, Shell, TransferJob};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

pub struct RemoteState {
    dir: PathBuf,
    vault: Mutex<Option<Vault>>,
    sessions: tokio::sync::Mutex<HashMap<u64, Arc<Client>>>,
    sftp: tokio::sync::Mutex<HashMap<u64, Arc<Sftp>>>,
    shells: tokio::sync::Mutex<HashMap<u64, Arc<Shell>>>,
    forwards: Mutex<HashMap<u64, Forward>>,
    next: AtomicU64,
}

impl RemoteState {
    pub fn new(app: &AppHandle) -> Self {
        let dir = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook"));
        RemoteState {
            dir,
            vault: Mutex::new(None),
            sessions: Default::default(),
            sftp: Default::default(),
            shells: Default::default(),
            forwards: Default::default(),
            next: AtomicU64::new(1),
        }
    }

    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    fn vault_path(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    fn hosts_path(&self) -> PathBuf {
        self.dir.join("remote_hosts.json")
    }

    pub(crate) fn known(&self) -> KnownHosts {
        KnownHosts::new(self.dir.join("known_hosts"))
    }

    pub(crate) fn hosts(&self) -> Vec<HostProfile> {
        std::fs::read_to_string(self.hosts_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub(crate) fn save_host_profile(&self, mut profile: HostProfile) -> CmdResult<HostProfile> {
        if profile.host.trim().is_empty() || profile.user.trim().is_empty() {
            return Err("host and user are required".into());
        }
        if profile.id.is_empty() {
            profile.id = format!(
                "h{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
        }
        if profile.name.trim().is_empty() {
            profile.name = format!("{}@{}", profile.user, profile.host);
        }
        let mut hosts = self.hosts();
        match hosts.iter_mut().find(|h| h.id == profile.id) {
            Some(h) => *h = profile.clone(),
            None => hosts.push(profile.clone()),
        }
        std::fs::create_dir_all(&self.dir).map_err(err)?;
        std::fs::write(
            self.hosts_path(),
            serde_json::to_string_pretty(&hosts).expect("serializes"),
        )
        .map_err(err)?;
        Ok(profile)
    }

    /// Key text bound to a Git remote URL (`git:<url>`), when the vault is unlocked.
    pub fn git_key(&self, url: &str) -> Option<zeroize::Zeroizing<String>> {
        let g = self.vault.lock().unwrap();
        g.as_ref()?.openssh_for(&format!("git:{url}")).ok().flatten()
    }

    pub(crate) fn vault_exists(&self) -> bool {
        Vault::exists(&self.vault_path())
    }

    pub(crate) fn vault_unlocked(&self) -> bool {
        self.vault.lock().unwrap().as_ref().is_some_and(|v| v.is_unlocked())
    }

    pub(crate) fn with_vault<T>(&self, f: impl FnOnce(&mut Vault) -> Result<T, mn_keyvault::VaultError>) -> CmdResult<T> {
        let mut g = self.vault.lock().unwrap();
        let v = g.as_mut().ok_or("the key vault is locked")?;
        f(v).map_err(err)
    }

    async fn client(&self, session: u64) -> CmdResult<Arc<Client>> {
        self.sessions.lock().await.get(&session).cloned().ok_or_else(|| "not connected".into())
    }

    async fn sftp(&self, session: u64) -> CmdResult<Arc<Sftp>> {
        if let Some(s) = self.sftp.lock().await.get(&session) {
            return Ok(s.clone());
        }
        let s = Arc::new(self.client(session).await?.sftp().await.map_err(err)?);
        self.sftp.lock().await.insert(session, s.clone());
        Ok(s)
    }
}

// ---------------------------------------------------------------- vault

#[tauri::command]
pub fn vault_status(rs: State<'_, RemoteState>) -> Value {
    json!({ "exists": Vault::exists(&rs.vault_path()), "unlocked": rs.vault.lock().unwrap().as_ref().is_some_and(|v| v.is_unlocked()) })
}

/// Unlock with the passphrase remembered in the OS keychain. `Ok(false)` when none is stored.
#[tauri::command]
pub async fn vault_open_keychain(rs: State<'_, RemoteState>) -> CmdResult<bool> {
    let Some(pass) = super::keychain::get("keyvault") else { return Ok(false) };
    match vault_open(pass, false, rs).await {
        Ok(()) => Ok(true),
        Err(e) => {
            // A stale entry (passphrase changed elsewhere): forget it rather than fail every time.
            let _ = super::keychain::delete("keyvault");
            Err(format!("the passphrase in the OS keychain no longer works and was removed ({e})"))
        }
    }
}

#[tauri::command]
pub async fn vault_open(passphrase: String, create: bool, rs: State<'_, RemoteState>) -> CmdResult<()> {
    let path = rs.vault_path();
    // Argon2id is deliberately slow; keep it off the UI thread.
    let v = tauri::async_runtime::spawn_blocking(move || if create { Vault::create(&path, &passphrase) } else { Vault::unlock(&path, &passphrase) })
        .await
        .map_err(err)?
        .map_err(err)?;
    *rs.vault.lock().unwrap() = Some(v);
    Ok(())
}

#[tauri::command]
pub fn vault_lock(rs: State<'_, RemoteState>) {
    if let Some(mut v) = rs.vault.lock().unwrap().take() {
        v.lock();
    }
}

#[tauri::command]
pub fn vault_keys(rs: State<'_, RemoteState>) -> CmdResult<Value> {
    rs.with_vault(|v| Ok(json!({ "keys": v.keys()?, "associations": v.associations()? })))
}

#[tauri::command]
pub async fn vault_generate(kind: KeyKind, name: String, rs: State<'_, RemoteState>) -> CmdResult<KeyInfo> {
    // RSA generation can take seconds; the vault mutex is a std mutex, so
    // take the vault out, work on a blocking thread, then put it back.
    let mut v = rs.vault.lock().unwrap().take().ok_or("the key vault is locked")?;
    let (v, r) = tauri::async_runtime::spawn_blocking(move || {
        let r = v.generate(kind, &name);
        (v, r)
    })
    .await
    .map_err(err)?;
    *rs.vault.lock().unwrap() = Some(v);
    r.map_err(err)
}

#[tauri::command]
pub fn vault_import(name: String, text: String, passphrase: Option<String>, rs: State<'_, RemoteState>) -> CmdResult<KeyInfo> {
    rs.with_vault(|v| v.import(&name, &text, passphrase.as_deref().filter(|p| !p.is_empty())))
}

#[tauri::command]
pub fn vault_remove(id: String, rs: State<'_, RemoteState>) -> CmdResult<()> {
    rs.with_vault(|v| v.remove(&id))
}

/// Export a vault private key as OpenSSH text encrypted with `passphrase`
/// (8+ characters; the vault refuses weaker ones). With `save`, a native
/// save dialog picks the file, written owner-only (0600); a cancelled dialog
/// gives `saved: null`. The text is always returned for copying.
#[tauri::command]
pub async fn vault_export_private(id: String, passphrase: String, save: bool, app: AppHandle, rs: State<'_, RemoteState>) -> CmdResult<Value> {
    let text = rs.with_vault(|v| v.export_private(&id, &passphrase))?;
    let mut saved = None;
    if save {
        use tauri_plugin_dialog::DialogExt;
        let name = rs.with_vault(|v| v.keys())?.into_iter().find(|k| k.id == id).map(|k| k.name).unwrap_or_else(|| "key".into());
        let file = format!("id_{}", name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>());
        let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_title("Save encrypted private key").set_file_name(&file).blocking_save_file())
            .await
            .map_err(err)?;
        if let Some(p) = picked {
            let path = p.into_path().map_err(err)?;
            write_private(&path, text.as_bytes()).map_err(err)?;
            saved = Some(path.display().to_string());
        }
    }
    Ok(json!({ "text": text.as_str(), "saved": saved }))
}

/// Write a secret file readable only by its owner.
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // An existing file keeps its old mode on open; tighten it.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(data)?;
    f.sync_all()
}

#[tauri::command]
pub fn vault_associate(target: String, key_id: Option<String>, rs: State<'_, RemoteState>) -> CmdResult<()> {
    rs.with_vault(|v| match &key_id {
        Some(k) => v.associate(&target, k),
        None => v.dissociate(&target),
    })
}

// ---------------------------------------------------------------- hosts

#[tauri::command]
pub fn hosts_list(rs: State<'_, RemoteState>) -> Vec<HostProfile> {
    rs.hosts()
}

#[tauri::command]
pub fn hosts_save(profile: HostProfile, rs: State<'_, RemoteState>) -> CmdResult<HostProfile> {
    rs.save_host_profile(profile)
}

#[tauri::command]
pub fn hosts_remove(id: String, rs: State<'_, RemoteState>) -> CmdResult<()> {
    let hosts: Vec<HostProfile> = rs.hosts().into_iter().filter(|h| h.id != id).collect();
    std::fs::write(rs.hosts_path(), serde_json::to_string_pretty(&hosts).expect("serializes")).map_err(err)
}

// ---------------------------------------------------------------- sessions

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ConnectResult {
    Connected { session: u64 },
    /// First connection: show the fingerprint and ask the user.
    UnknownHost { fingerprint: String },
}

#[tauri::command]
pub async fn remote_connect(
    host_id: String,
    password: Option<String>,
    accept_fingerprint: Option<String>,
    rs: State<'_, RemoteState>,
) -> CmdResult<ConnectResult> {
    let profile = rs.hosts().into_iter().find(|h| h.id == host_id).ok_or("unknown host profile")?;
    let auth = match password.filter(|p| !p.is_empty()) {
        Some(p) => Auth::Password(p),
        None => {
            let key = rs.with_vault(|v| {
                let k = v.key_for(&format!("host:{}", profile.id))?.ok_or(mn_keyvault::VaultError::NoKey("(no key associated with this host)".into()))?;
                v.private_key(&k.id)
            })?;
            Auth::Key(Box::new(key))
        }
    };
    match Client::connect(&profile, auth, &rs.known(), accept_fingerprint.as_deref()).await {
        Ok(c) => {
            let id = rs.id();
            rs.sessions.lock().await.insert(id, Arc::new(c));
            Ok(ConnectResult::Connected { session: id })
        }
        Err(RemoteError::UnknownHost { fingerprint, .. }) => Ok(ConnectResult::UnknownHost { fingerprint }),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub async fn remote_disconnect(session: u64, rs: State<'_, RemoteState>) -> CmdResult<()> {
    rs.sftp.lock().await.remove(&session);
    if let Some(c) = rs.sessions.lock().await.remove(&session) {
        c.disconnect().await;
    }
    Ok(())
}

#[tauri::command]
pub async fn remote_exec(session: u64, command: String, rs: State<'_, RemoteState>) -> CmdResult<mn_remote::ExecOutput> {
    rs.client(session).await?.exec(&command).await.map_err(err)
}

#[tauri::command]
pub async fn shell_open(session: u64, cols: u32, rows: u32, app: AppHandle, rs: State<'_, RemoteState>) -> CmdResult<u64> {
    let id = rs.id();
    let c = rs.client(session).await?;
    let sh = c
        .shell(cols, rows, move |d| {
            let payload = match d {
                Some(b) => json!({ "shell": id, "data": base64::engine::general_purpose::STANDARD.encode(b) }),
                None => json!({ "shell": id, "closed": true }),
            };
            let _ = app.emit("remote://shell", payload);
        })
        .await
        .map_err(err)?;
    rs.shells.lock().await.insert(id, Arc::new(sh));
    Ok(id)
}

async fn shell(rs: &RemoteState, id: u64) -> CmdResult<Arc<Shell>> {
    rs.shells.lock().await.get(&id).cloned().ok_or_else(|| "shell closed".into())
}

#[tauri::command]
pub async fn shell_write(shell_id: u64, data: String, rs: State<'_, RemoteState>) -> CmdResult<()> {
    shell(&rs, shell_id).await?.write(data.as_bytes()).await.map_err(err)
}

#[tauri::command]
pub async fn shell_resize(shell_id: u64, cols: u32, rows: u32, rs: State<'_, RemoteState>) -> CmdResult<()> {
    shell(&rs, shell_id).await?.resize(cols, rows).await.map_err(err)
}

#[tauri::command]
pub async fn shell_close(shell_id: u64, rs: State<'_, RemoteState>) -> CmdResult<()> {
    if let Some(s) = rs.shells.lock().await.remove(&shell_id) {
        s.close().await;
    }
    Ok(())
}

// ---------------------------------------------------------------- sftp

#[tauri::command]
pub async fn sftp_list(session: u64, path: Option<String>, rs: State<'_, RemoteState>) -> CmdResult<Value> {
    let s = rs.sftp(session).await?;
    let path = match path.filter(|p| !p.is_empty()) {
        Some(p) => p,
        None => s.home().await.map_err(err)?,
    };
    let entries = s.list(&path).await.map_err(err)?;
    Ok(json!({ "path": path, "entries": entries }))
}

#[tauri::command]
pub async fn sftp_read(session: u64, path: String, rs: State<'_, RemoteState>) -> CmdResult<String> {
    let bytes = rs.sftp(session).await?.read(&path, 4 << 20).await.map_err(err)?;
    String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text"))
}

#[tauri::command]
pub async fn sftp_write(session: u64, path: String, text: String, rs: State<'_, RemoteState>) -> CmdResult<()> {
    rs.sftp(session).await?.write_atomic(&path, text.as_bytes()).await.map_err(err)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FsOp {
    Mkdir { path: String },
    Remove { path: String },
    Rename { from: String, to: String },
}

#[tauri::command]
pub async fn sftp_op(session: u64, op: FsOp, rs: State<'_, RemoteState>) -> CmdResult<()> {
    let s = rs.sftp(session).await?;
    match op {
        FsOp::Mkdir { path } => s.mkdir(&path).await,
        FsOp::Remove { path } => s.remove(&path).await,
        FsOp::Rename { from, to } => s.rename(&from, &to).await,
    }
    .map_err(err)
}

#[derive(Deserialize)]
#[serde(tag = "dir", rename_all = "snake_case")]
pub enum UiJob {
    /// `local` is project-relative.
    Upload { local: String, remote: String },
    Download { remote: String, local: String },
}

/// Run a transfer queue; progress arrives as `remote://transfer` events.
#[tauri::command]
pub async fn transfer_run(
    session: u64,
    jobs: Vec<UiJob>,
    conflict: Conflict,
    app: AppHandle,
    state: State<'_, AppState>,
    rs: State<'_, RemoteState>,
) -> CmdResult<u64> {
    let root = state.root()?;
    let jobs: Vec<TransferJob> = jobs
        .into_iter()
        .map(|j| {
            Ok(match j {
                UiJob::Upload { local, remote } => TransferJob::Upload { local: resolve(&root, &local)?, remote },
                UiJob::Download { remote, local } => TransferJob::Download { remote, local: resolve(&root, &local)? },
            })
        })
        .collect::<CmdResult<_>>()?;
    let s = rs.sftp(session).await?;
    let id = rs.id();
    let last = Arc::new(Mutex::new(std::time::Instant::now()));
    tauri::async_runtime::spawn(async move {
        s.run_queue(&jobs, conflict, |e| {
            // Throttle progress events to ~20/s.
            if let mn_remote::TransferEvent::Progress { done, total, .. } = &e {
                let mut l = last.lock().unwrap();
                if done < total && l.elapsed().as_millis() < 50 {
                    return;
                }
                *l = std::time::Instant::now();
            }
            let _ = app.emit("remote://transfer", json!({ "queue": id, "event": e }));
        })
        .await;
        let _ = app.emit("remote://transfer", json!({ "queue": id, "finished": true }));
    });
    Ok(id)
}

#[tauri::command]
pub async fn forward_start(session: u64, local_port: u16, remote_host: String, remote_port: u16, rs: State<'_, RemoteState>) -> CmdResult<Value> {
    let c = rs.client(session).await?;
    let f = c.forward_local(local_port, &remote_host, remote_port).await.map_err(err)?;
    let id = rs.id();
    let port = f.local_port;
    rs.forwards.lock().unwrap().insert(id, f);
    Ok(json!({ "id": id, "local_port": port }))
}

#[tauri::command]
pub fn forward_stop(id: u64, rs: State<'_, RemoteState>) {
    if let Some(f) = rs.forwards.lock().unwrap().remove(&id) {
        f.stop();
    }
}

/// Install a vault key on the connected host (`ssh-copy-id`).
#[tauri::command]
pub async fn remote_copy_id(session: u64, key_id: String, rs: State<'_, RemoteState>) -> CmdResult<bool> {
    let public = rs.with_vault(|v| {
        v.keys()?.into_iter().find(|k| k.id == key_id).map(|k| k.public).ok_or(mn_keyvault::VaultError::NoKey(key_id.clone()))
    })?;
    rs.sftp(session).await?.copy_id(&public, None).await.map_err(err)
}

#[cfg(test)]
mod tests {
    use super::write_private;

    #[test]
    fn exported_key_file_is_owner_only_even_when_overwriting() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("id_test");
        std::fs::write(&p, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_private(&p, b"secret").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
