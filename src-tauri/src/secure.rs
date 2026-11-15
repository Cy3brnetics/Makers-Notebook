//! Vault and selective note encryption glue (Phase 8d).
//!
//! The crypto lives in `mn-vault`; this module holds the unlocked keys in
//! memory, enforces the idle auto-lock, and makes sure a note that is
//! encrypted on disk is only ever written back as ciphertext.
//!
//! Keys: the notes keyring is `.maker/notes.keyring.json` in the project (it
//! holds only wrapped keys); the Response Vault lives in the app data dir.
//! Plaintext of an open note exists only in the webview editor and in the
//! IPC reply; it is never written to the history store, the search index,
//! temp files or the event bus.

use super::{atomic_write, err, resolve, AppState, CmdResult};
use mn_vault::{note, DataKey, KdfParams, Keyring, Vault};
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tauri::State;

pub const DEFAULT_IDLE_MINUTES: u64 = 15;
const KEYRING_REL: &str = ".maker/notes.keyring.json";

// ------------------------------------------------------------------ notes core

struct Unlocked {
    root: PathBuf,
    key: DataKey,
    key_id: String,
}

/// Notes key held in memory for one project.
#[derive(Default)]
pub struct Notes {
    unlocked: Option<Unlocked>,
}

pub fn keyring_path(root: &Path) -> PathBuf {
    root.join(KEYRING_REL)
}

/// Refuse a plaintext write over an encrypted note. Every generic write path
/// must call this; encrypted notes are written only through [`Notes::save`].
pub fn guard_not_encrypted(full: &Path) -> CmdResult<()> {
    if let Ok(mut f) = std::fs::File::open(full) {
        use std::io::Read;
        let mut head = [0u8; 256];
        let n = f.read(&mut head).unwrap_or(0);
        if note::is_armored_bytes(&head[..n]) {
            return Err("this note is encrypted: it can only be saved through the encrypted-note path".into());
        }
    }
    Ok(())
}

impl Notes {
    pub fn configured(root: &Path) -> bool {
        keyring_path(root).is_file()
    }

    pub fn is_unlocked_for(&self, root: &Path) -> bool {
        self.unlocked.as_ref().is_some_and(|u| u.root == root)
    }

    pub fn lock(&mut self) {
        if let Some(mut u) = self.unlocked.take() {
            u.key.zeroize_now();
        }
    }

    /// First use: create the keyring. Returns the recovery key (show once).
    pub fn setup(&mut self, root: &Path, passphrase: &str, kdf: KdfParams) -> CmdResult<String> {
        if Self::configured(root) {
            return Err("encryption is already set up for this project".into());
        }
        let (ring, key, rk) = Keyring::create(passphrase, kdf).map_err(err)?;
        ring.save(&keyring_path(root)).map_err(err)?;
        self.lock();
        self.unlocked = Some(Unlocked { root: root.to_path_buf(), key, key_id: ring.key_id().to_string() });
        Ok(rk.expose().to_string())
    }

    pub fn unlock(&mut self, root: &Path, secret: &str, recovery: bool) -> CmdResult<()> {
        let ring = Keyring::load(&keyring_path(root)).map_err(err)?;
        let key = if recovery { ring.unlock_with_recovery(secret) } else { ring.unlock(secret) }.map_err(err)?;
        self.lock();
        self.unlocked = Some(Unlocked { root: root.to_path_buf(), key, key_id: ring.key_id().to_string() });
        Ok(())
    }

    fn key(&self, root: &Path) -> CmdResult<&Unlocked> {
        self.unlocked.as_ref().filter(|u| u.root == root).ok_or_else(|| "locked: enter the passphrase first".to_string())
    }

    /// Encrypt `text` into `full`. Any plaintext file there is overwritten in
    /// place first (best effort), then replaced atomically with ciphertext.
    pub fn encrypt(&self, root: &Path, full: &Path, text: &str) -> CmdResult<()> {
        let u = self.key(root)?;
        guard_not_encrypted(full).map_err(|_| "already encrypted".to_string())?;
        let armored = note::encrypt(&u.key, &u.key_id, text.as_bytes()).map_err(err)?;
        if full.is_file() {
            let _ = mn_vault::shred_in_place(full);
        }
        atomic_write(full, armored.as_bytes()).map_err(err)
    }

    pub fn open(&self, root: &Path, full: &Path) -> CmdResult<String> {
        let u = self.key(root)?;
        let armored = std::fs::read_to_string(full).map_err(err)?;
        let secret = note::decrypt(&u.key, &u.key_id, &armored).map_err(err)?;
        secret.as_str().map(str::to_owned).map_err(err)
    }

    /// Re-encrypt an open note. The target must already be encrypted, so this
    /// can never turn into a plaintext write.
    pub fn save(&self, root: &Path, full: &Path, text: &str) -> CmdResult<()> {
        let u = self.key(root)?;
        let existing = std::fs::read(full).map_err(err)?;
        if !note::is_armored_bytes(&existing) {
            return Err("not an encrypted note".into());
        }
        let armored = note::encrypt(&u.key, &u.key_id, text.as_bytes()).map_err(err)?;
        atomic_write(full, armored.as_bytes()).map_err(err)
    }

    /// Remove encryption from a note: the plaintext is written back to disk on purpose.
    pub fn decrypt_permanently(&self, root: &Path, full: &Path) -> CmdResult<()> {
        let text = self.open(root, full)?;
        atomic_write(full, text.as_bytes()).map_err(err)
    }
}

// -------------------------------------------------------------------- state

struct Inner {
    notes: Notes,
    vault: Option<Vault>,
    last: Instant,
    idle: Duration,
}

impl Inner {
    fn any_unlocked(&self) -> bool {
        self.notes.unlocked.is_some() || self.vault.as_ref().is_some_and(|v| v.is_unlocked())
    }

    fn lock_all(&mut self) {
        self.notes.lock();
        if let Some(v) = self.vault.as_mut() {
            v.panic();
        }
    }
}

type OnLock = Arc<dyn Fn(&str) + Send + Sync>;

pub struct SecureState {
    inner: Arc<Mutex<Inner>>,
    on_lock: OnLock,
}

impl SecureState {
    /// `on_lock(reason)` runs after an automatic lock so the UI can close decrypted editors.
    pub fn new(on_lock: OnLock) -> Self {
        let inner = Arc::new(Mutex::new(Inner {
            notes: Notes::default(),
            vault: None,
            last: Instant::now(),
            idle: Duration::from_secs(DEFAULT_IDLE_MINUTES * 60),
        }));
        let weak: Weak<Mutex<Inner>> = Arc::downgrade(&inner);
        let cb = on_lock.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            let Some(strong) = weak.upgrade() else { break };
            let fired = {
                let mut g = strong.lock().unwrap();
                if g.any_unlocked() && g.last.elapsed() >= g.idle {
                    g.lock_all();
                    true
                } else {
                    false
                }
            };
            if fired {
                cb("idle");
            }
        });
        SecureState { inner, on_lock }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut g = self.inner.lock().unwrap();
        g.last = Instant::now();
        f(&mut g)
    }

    /// Run `f` with the Response Vault, if it is set up and unlocked (for the AI layer).
    pub fn with_response_vault<R>(&self, f: impl FnOnce(&Vault) -> R) -> Option<R> {
        let g = self.inner.lock().unwrap();
        g.vault.as_ref().filter(|v| v.is_unlocked()).map(f)
    }

    /// Count AI use as activity so the idle lock does not cut a chat short.
    pub fn touch(&self) {
        self.with(|_| ());
    }

    /// Zero every key. Used by the panic switch and the idle timer.
    pub fn panic(&self) {
        self.inner.lock().unwrap().lock_all();
        (self.on_lock)("panic");
    }
}

fn vault_dir(state: &AppState) -> PathBuf {
    state.data_dir.join("response-vault")
}

fn kdf() -> KdfParams {
    KdfParams::default()
}

// ----------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct ScopeStatus {
    configured: bool,
    unlocked: bool,
}

#[derive(Serialize)]
pub struct SecureStatus {
    notes: ScopeStatus,
    vault: ScopeStatus,
    idle_minutes: u64,
}

#[tauri::command]
pub fn secure_status(state: State<'_, AppState>) -> SecureStatus {
    let root = state.root().ok();
    let vdir = vault_dir(&state);
    // Reading status is not activity: it must not postpone the idle lock.
    let g = state.secure.inner.lock().unwrap();
    SecureStatus {
        notes: ScopeStatus {
            configured: root.as_deref().is_some_and(Notes::configured),
            unlocked: root.as_deref().is_some_and(|r| g.notes.is_unlocked_for(r)),
        },
        vault: ScopeStatus { configured: Vault::exists(&vdir), unlocked: g.vault.as_ref().is_some_and(|v| v.is_unlocked()) },
        idle_minutes: g.idle.as_secs() / 60,
    }
}

/// First-time setup for `scope` ("notes" or "vault"). Returns the recovery key; it is not stored in the clear.
#[tauri::command]
pub fn secure_setup(scope: String, passphrase: String, state: State<'_, AppState>) -> CmdResult<String> {
    match scope.as_str() {
        "notes" => {
            let root = state.root()?;
            state.secure.with(|i| i.notes.setup(&root, &passphrase, kdf()))
        }
        "vault" => {
            let dir = vault_dir(&state);
            let (v, rk) = Vault::create(&dir, &passphrase, kdf()).map_err(err)?;
            state.secure.with(|i| i.vault = Some(v));
            Ok(rk.expose().to_string())
        }
        _ => Err("unknown scope".into()),
    }
}

#[tauri::command]
pub fn secure_unlock(scope: String, secret: String, recovery: bool, state: State<'_, AppState>) -> CmdResult<()> {
    match scope.as_str() {
        "notes" => {
            let root = state.root()?;
            state.secure.with(|i| i.notes.unlock(&root, &secret, recovery))
        }
        "vault" => {
            let dir = vault_dir(&state);
            let mut v = Vault::open(&dir).map_err(err)?;
            if recovery { v.unlock_with_recovery(&secret) } else { v.unlock(&secret) }.map_err(err)?;
            state.secure.with(|i| i.vault = Some(v));
            Ok(())
        }
        _ => Err("unknown scope".into()),
    }
}

/// Lock one scope. The UI closes decrypted editors itself.
#[tauri::command]
pub fn secure_lock(scope: String, state: State<'_, AppState>) -> CmdResult<()> {
    state.secure.with(|i| match scope.as_str() {
        "notes" => {
            i.notes.lock();
            Ok(())
        }
        "vault" => {
            if let Some(v) = i.vault.as_mut() {
                v.lock();
            }
            Ok(())
        }
        _ => Err("unknown scope".into()),
    })
}

/// Panic switch (`Ctrl+Alt+Shift+Z`): zero all keys, lock everything.
#[tauri::command]
pub fn secure_panic(state: State<'_, AppState>) -> Vec<String> {
    state.secure.panic();
    // Also: drop Project Vault keys, power off the key VM, lock workspaces.
    crate::projvault::panic();
    crate::workspace::close_all()
}

/// Activity ping from the UI (typing in a decrypted note) so a long edit session is not cut off.
#[tauri::command]
pub fn secure_touch(state: State<'_, AppState>) {
    state.secure.with(|_| ());
}

#[tauri::command]
pub fn secure_set_idle(minutes: u64, state: State<'_, AppState>) -> CmdResult<()> {
    if !(1..=24 * 60).contains(&minutes) {
        return Err("idle lock must be between 1 minute and 24 hours".into());
    }
    state.secure.with(|i| i.idle = Duration::from_secs(minutes * 60));
    Ok(())
}

#[tauri::command]
pub fn secure_change_passphrase(scope: String, old: String, new: String, state: State<'_, AppState>) -> CmdResult<()> {
    match scope.as_str() {
        "notes" => {
            let root = state.root()?;
            let path = keyring_path(&root);
            let mut ring = Keyring::load(&path).map_err(err)?;
            ring.change_passphrase(&old, &new).map_err(err)?;
            ring.save(&path).map_err(err)
        }
        "vault" => {
            let mut v = Vault::open(&vault_dir(&state)).map_err(err)?;
            v.change_passphrase(&old, &new).map_err(err)
        }
        _ => Err("unknown scope".into()),
    }
}

/// Retention: delete Response Vault records older than `days` days.
#[tauri::command]
pub fn vault_purge(days: u32, state: State<'_, AppState>) -> CmdResult<usize> {
    let v = Vault::open(&vault_dir(&state)).map_err(err)?;
    // The AI credential record is not a prompt/response: retention must not delete API keys.
    let keep = crate::ai::protected_record_ids(&state.data_dir);
    let cutoff = mn_vault::store::now_ms().saturating_sub(days as u64 * 86_400_000);
    let mut n = 0;
    for m in v.list().map_err(err)? {
        if m.created_ms < cutoff && !keep.contains(&m.id) {
            v.delete(&m.id).map_err(err)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Encrypt a note. `text` is the editor's current content so no plaintext
/// round trip through the disk is needed. Erases the note's local history and
/// search entry. Earlier project snapshots may still hold the old plaintext.
#[tauri::command]
pub fn note_encrypt(path: String, text: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    state.secure.with(|i| i.notes.encrypt(&root, &full, &text))?;
    if let Ok(h) = state.history() {
        let dir = h.entry_dir(&path);
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let _ = mn_vault::shred_in_place(&e.path());
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    if let Some(idx) = state.search.lock().unwrap().as_mut() {
        let _ = idx.remove(&path);
    }
    state.publish(mn_events::Topic::FileSave, "editor", json!({ "file": path }));
    Ok(())
}

#[tauri::command]
pub fn note_open(path: String, state: State<'_, AppState>) -> CmdResult<String> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    state.secure.with(|i| i.notes.open(&root, &full))
}

#[tauri::command]
pub fn note_save(path: String, text: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    state.secure.with(|i| i.notes.save(&root, &full, &text))?;
    // No history record, no index update: only the event, with the path.
    state.publish(mn_events::Topic::FileSave, "editor", json!({ "file": path }));
    Ok(())
}

#[tauri::command]
pub fn note_decrypt(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    let full = resolve(&root, &path)?;
    state.secure.with(|i| i.notes.decrypt_permanently(&root, &full))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PASS: &str = "correct horse battery";
    const SECRET: &str = "wifi password hunter2-UNIQUE-MARKER";

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }

    fn assert_no_plaintext(root: &Path) {
        let mut files = Vec::new();
        walk(root, &mut files);
        for f in files {
            let b = fs::read(&f).unwrap();
            assert!(!b.windows(6).any(|w| w == b"UNIQUE"), "plaintext found in {}", f.display());
        }
    }

    fn setup() -> (tempfile::TempDir, Notes, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut n = Notes::default();
        let rk = n.setup(dir.path(), PASS, KdfParams::insecure_for_tests()).unwrap();
        let full = dir.path().join("secret.md");
        (dir, n, full, rk)
    }

    #[test]
    fn saving_an_encrypted_note_never_writes_plaintext() {
        let (dir, n, full, _) = setup();
        let root = dir.path();
        // An existing plaintext note is encrypted; autosave-style saves follow.
        fs::write(&full, format!("# old\n{SECRET}\n")).unwrap();
        n.encrypt(root, &full, &format!("# note\n{SECRET}\n#encrypted\n")).unwrap();
        assert_no_plaintext(root);
        for i in 0..5 {
            n.save(root, &full, &format!("# note {i}\n{SECRET} {i}\n#encrypted\n")).unwrap();
            assert_no_plaintext(root);
        }
        // No leftover temp file either.
        let mut files = Vec::new();
        walk(root, &mut files);
        assert!(files.iter().all(|f| f.extension().map(|e| e != "mn-tmp").unwrap_or(true)), "{files:?}");
        // Still readable in memory.
        assert!(n.open(root, &full).unwrap().contains("note 4"));
        assert!(note::is_armored(&fs::read_to_string(&full).unwrap()));
    }

    #[test]
    fn plaintext_write_over_encrypted_note_is_refused() {
        let (dir, n, full, _) = setup();
        n.encrypt(dir.path(), &full, SECRET).unwrap();
        assert!(guard_not_encrypted(&full).is_err());
        assert!(guard_not_encrypted(&dir.path().join("new.md")).is_ok());
        fs::write(dir.path().join("plain.md"), "hello").unwrap();
        assert!(guard_not_encrypted(&dir.path().join("plain.md")).is_ok());
    }

    #[test]
    fn save_requires_an_unlocked_key_and_an_encrypted_target() {
        let (dir, mut n, full, _) = setup();
        let root = dir.path();
        fs::write(&full, "plain").unwrap();
        assert!(n.save(root, &full, SECRET).is_err(), "save never creates plaintext or encrypts silently");
        assert_eq!(fs::read_to_string(&full).unwrap(), "plain");
        n.encrypt(root, &full, SECRET).unwrap();
        n.lock();
        assert!(n.save(root, &full, "x").is_err());
        assert!(n.open(root, &full).is_err());
        assert!(n.encrypt(root, &full, "x").is_err());
        assert_no_plaintext(root);
    }

    #[test]
    fn lock_and_unlock_with_passphrase_and_recovery_key() {
        let (dir, mut n, full, rk) = setup();
        let root = dir.path();
        n.encrypt(root, &full, SECRET).unwrap();
        n.lock();
        assert!(!n.is_unlocked_for(root));
        assert!(n.unlock(root, "wrong passphrase!", false).is_err());
        n.unlock(root, PASS, false).unwrap();
        assert_eq!(n.open(root, &full).unwrap(), SECRET);
        n.lock();
        n.unlock(root, &rk, true).unwrap();
        assert_eq!(n.open(root, &full).unwrap(), SECRET);
        // A different project root does not inherit the key.
        assert!(!n.is_unlocked_for(&root.join("other")));
    }

    #[test]
    fn decrypt_permanently_restores_plaintext() {
        let (dir, n, full, _) = setup();
        n.encrypt(dir.path(), &full, SECRET).unwrap();
        n.decrypt_permanently(dir.path(), &full).unwrap();
        assert_eq!(fs::read_to_string(&full).unwrap(), SECRET);
        assert!(guard_not_encrypted(&full).is_ok());
    }

    #[test]
    fn setup_twice_is_refused() {
        let (dir, mut n, _, _) = setup();
        assert!(n.setup(dir.path(), PASS, KdfParams::insecure_for_tests()).is_err());
    }
}
