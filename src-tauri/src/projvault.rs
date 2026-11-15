//! Project Vault column (§3.4.6) and the micro-VM key daemon (§3.13.3 mode 3).
//!
//! One vault is open at a time. It lives on its own worker thread (the FAT
//! layer is not thread-safe) and commands send it closures. Encrypted vaults
//! unlock with a passphrase (key in this process) or through the key VM (key
//! never in this process). Long operations report `vault://progress` and
//! finish with `vault://done`.

use super::CmdResult;
use mn_enclave::{Enclave, EnclaveKeys};
use mn_projvault::crypto::AeadKind;
use mn_projvault::{ArchiveOptions, Compression, Layout, NewKey, Vault, VaultOptions};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter};

type Job = Box<dyn FnOnce(&mut Option<Vault>) + Send>;

fn worker() -> &'static Mutex<mpsc::Sender<Job>> {
    static W: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    W.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("project-vault".into())
            .spawn(move || {
                let mut vault: Option<Vault> = None;
                for job in rx {
                    job(&mut vault);
                }
            })
            .expect("vault worker");
        Mutex::new(tx)
    })
}

/// Run `f` on the vault thread and wait for its result.
fn on_vault<T: Send + 'static>(f: impl FnOnce(&mut Option<Vault>) -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::sync_channel(1);
    worker()
        .lock()
        .unwrap()
        .send(Box::new(move |v| {
            let _ = tx.send(f(v));
        }))
        .expect("vault worker alive");
    rx.recv().expect("vault worker answered")
}

/// Same, from an async command (keeps Tauri's threads free).
async fn vault_call<T: Send + 'static>(f: impl FnOnce(&mut Option<Vault>) -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || on_vault(f)).await.map_err(e)?
}

fn open_vault(v: &mut Option<Vault>) -> CmdResult<&mut Vault> {
    v.as_mut().ok_or_else(|| "no vault is open".to_string())
}

fn enclave_slot() -> &'static Mutex<Option<Arc<Mutex<Enclave>>>> {
    static E: OnceLock<Mutex<Option<Arc<Mutex<Enclave>>>>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(None))
}

fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

/// The key VM, started if it isn't running.
fn enclave() -> CmdResult<Arc<Mutex<Enclave>>> {
    let mut s = enclave_slot().lock().unwrap();
    if let Some(en) = &*s {
        if en.lock().unwrap().status().is_ok() {
            return Ok(en.clone());
        }
    }
    let cfg = mn_enclave::Config::detect().map_err(e)?;
    let en = Arc::new(Mutex::new(Enclave::start(&cfg).map_err(e)?));
    *s = Some(en.clone());
    Ok(en)
}

/// Panic switch: drop vault keys and power the key VM off.
pub fn panic() {
    if let Some(en) = enclave_slot().lock().unwrap().take() {
        en.lock().unwrap().power_off();
    }
    let _ = worker().lock().unwrap().send(Box::new(|v| {
        if let Some(v) = v.as_mut() {
            v.lock();
        }
    }));
}

fn info(v: &Vault) -> Value {
    json!({ "path": v.path(), "header": v.header(), "locked": v.is_locked(), "unclean": v.unclean(), "stats": v.stats().ok() })
}

#[derive(Deserialize)]
pub struct CreateOpts {
    size_gb: u64,
    layout: Layout,
    compression: String,
    level: Option<i32>,
    dedup: bool,
    /// "none" | "chacha20poly1305" | "aes256gcm"
    encryption: String,
    /// "passphrase" | "enclave"
    key: String,
}

#[tauri::command]
pub async fn pvault_create(path: String, opts: CreateOpts, passphrase: Option<String>) -> CmdResult<Value> {
    let p = PathBuf::from(&path);
    if !p.is_absolute() {
        return Err("choose a full path for the vault file".into());
    }
    let encryption = match opts.encryption.as_str() {
        "none" => None,
        "chacha20poly1305" => Some(AeadKind::ChaCha20Poly1305),
        "aes256gcm" => Some(AeadKind::Aes256Gcm),
        o => return Err(format!("unknown cipher {o}")),
    };
    let compression = match opts.compression.as_str() {
        "none" => Compression::None,
        "lz4" => Compression::Lz4,
        _ => Compression::Zstd { level: opts.level.unwrap_or(3) },
    };
    let vo = VaultOptions { virtual_size: opts.size_gb.clamp(1, 16 * 1024) << 30, layout: opts.layout, compression, dedup: opts.dedup, encryption, ..Default::default() };
    let key = match (encryption, opts.key.as_str()) {
        (None, _) => NewKey::None,
        (Some(kind), "enclave") => {
            let pass = passphrase.ok_or("enter a passphrase")?;
            if pass.chars().count() < 8 {
                return Err("use a passphrase of at least 8 characters".into());
            }
            let (en, wrapped) = tauri::async_runtime::spawn_blocking(move || -> CmdResult<(Arc<Mutex<Enclave>>, Vec<u8>)> {
                let en = enclave()?;
                let w = en.lock().unwrap().create_key(mn_enclave::aead_of(kind), &pass, 64 * 1024, 3).map_err(e)?;
                Ok((en, w))
            })
            .await
            .map_err(e)??;
            use base64::Engine as _;
            NewKey::Service { service: Box::new(EnclaveKeys(en)), wrapped: base64::engine::general_purpose::STANDARD.encode(wrapped) }
        }
        (Some(_), _) => NewKey::Passphrase(passphrase.ok_or("enter a passphrase")?),
    };
    vault_call(move |slot| {
        *slot = None;
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(e)?;
        }
        let v = Vault::create(&p, &vo, key).map_err(e)?;
        let out = info(&v);
        *slot = Some(v);
        Ok(out)
    })
    .await
}

#[tauri::command]
pub async fn pvault_open(path: String) -> CmdResult<Value> {
    vault_call(move |slot| {
        *slot = None; // closes the previous vault cleanly
        let p = Path::new(&path);
        let v = Vault::open(p, true).or_else(|_| Vault::open(p, false)).map_err(e)?;
        let out = info(&v);
        *slot = Some(v);
        Ok(out)
    })
    .await
}

#[tauri::command]
pub async fn pvault_unlock(passphrase: String) -> CmdResult<Value> {
    let crypto = vault_call(|v| Ok(open_vault(v)?.header().crypto.clone())).await?.ok_or("this vault is not encrypted")?;
    if crypto.key == "enclave" {
        let en = tauri::async_runtime::spawn_blocking(move || -> CmdResult<Arc<Mutex<Enclave>>> {
            let en = enclave()?;
            use base64::Engine as _;
            let blob = base64::engine::general_purpose::STANDARD.decode(&crypto.wrapped).map_err(e)?;
            en.lock().unwrap().unlock(&blob, &passphrase).map_err(e)?;
            Ok(en)
        })
        .await
        .map_err(e)??;
        vault_call(move |v| {
            let v = open_vault(v)?;
            v.unlock_service(Box::new(EnclaveKeys(en))).map_err(e)?;
            Ok(info(v))
        })
        .await
    } else {
        vault_call(move |v| {
            let v = open_vault(v)?;
            v.unlock_passphrase(&passphrase).map_err(e)?;
            Ok(info(v))
        })
        .await
    }
}

#[tauri::command]
pub async fn pvault_lock() -> CmdResult<Value> {
    if let Some(en) = enclave_slot().lock().unwrap().as_ref() {
        let _ = en.lock().unwrap().lock();
    }
    vault_call(|v| {
        let v = open_vault(v)?;
        v.lock();
        Ok(info(v))
    })
    .await
}

#[tauri::command]
pub async fn pvault_close() -> CmdResult<()> {
    if let Some(en) = enclave_slot().lock().unwrap().as_ref() {
        let _ = en.lock().unwrap().lock();
    }
    vault_call(|v| {
        *v = None;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn pvault_info() -> CmdResult<Option<Value>> {
    vault_call(|v| Ok(v.as_ref().map(info))).await
}

#[tauri::command]
pub async fn pvault_projects() -> CmdResult<Value> {
    vault_call(|v| Ok(json!(open_vault(v)?.projects().map_err(e)?))).await
}

#[tauri::command]
pub async fn pvault_list(project: String, dir: String) -> CmdResult<Value> {
    vault_call(move |v| Ok(json!(open_vault(v)?.list(&project, &dir).map_err(e)?))).await
}

/// A file from the vault: text when it decodes as UTF-8, else its size.
#[tauri::command]
pub async fn pvault_read(project: String, path: String) -> CmdResult<Value> {
    vault_call(move |v| {
        let b = open_vault(v)?.read_file(&project, &path).map_err(e)?;
        let text = if b.len() <= 4 << 20 { String::from_utf8(b.clone()).ok().filter(|t| !t.contains('\0')) } else { None };
        Ok(json!({ "size": b.len(), "text": text }))
    })
    .await
}

#[tauri::command]
pub async fn pvault_search(query: String) -> CmdResult<Value> {
    vault_call(move |v| Ok(json!(open_vault(v)?.search(&query, 100).map_err(e)?))).await
}

#[tauri::command]
pub async fn pvault_stats() -> CmdResult<Value> {
    vault_call(|v| Ok(json!(open_vault(v)?.stats().map_err(e)?))).await
}

/// Queue a long job on the vault thread; it reports progress and `vault://done`.
fn job(app: AppHandle, kind: &'static str, f: impl FnOnce(&mut Vault, &mut dyn FnMut(Value)) -> CmdResult<Value> + Send + 'static) {
    let a2 = app.clone();
    let _ = worker().lock().unwrap().send(Box::new(move |slot| {
        let mut emit = |p: Value| {
            let _ = a2.emit("vault://progress", json!({ "job": kind, "progress": p }));
        };
        let r = match slot.as_mut() {
            Some(v) => f(v, &mut emit),
            None => Err("no vault is open".into()),
        };
        let _ = app.emit("vault://done", json!({ "job": kind, "ok": r.as_ref().ok(), "error": r.as_ref().err() }));
    }));
}

/// Archive a project folder. With `remove_source`, the folder is deleted
/// only after every archived file was read back from the vault and matched
/// the original byte for byte.
#[tauri::command]
pub fn pvault_archive(app: AppHandle, src: String, name: String, drop_rebuildable: bool, note: String, remove_source: bool) -> CmdResult<()> {
    let srcp = PathBuf::from(&src);
    if !srcp.is_dir() {
        return Err(format!("{src} is not a folder"));
    }
    job(app, "archive", move |v, emit| {
        let rep = v.archive(&srcp, &name, &ArchiveOptions { drop_rebuildable, note, ..Default::default() }, &mut |p| emit(json!(p))).map_err(e)?;
        let mut removed = false;
        if remove_source {
            let mut stack = vec![String::new()];
            while let Some(dir) = stack.pop() {
                for entry in v.list(&name, &dir).map_err(e)? {
                    match entry.kind.as_str() {
                        "dir" => stack.push(entry.path.clone()),
                        "file" => {
                            let stored = v.read_file(&name, &entry.path).map_err(e)?;
                            let orig = std::fs::read(srcp.join(&entry.path)).map_err(e)?;
                            if stored != orig {
                                return Err(format!("{} differs after archiving; the source folder was kept", entry.path));
                            }
                        }
                        _ => {}
                    }
                }
            }
            std::fs::remove_dir_all(&srcp).map_err(e)?;
            removed = true;
        }
        Ok(json!({ "report": rep, "removed": removed }))
    });
    Ok(())
}

/// Revive a project into `dest` (must not exist); optionally remove it from the vault after.
#[tauri::command]
pub fn pvault_extract(app: AppHandle, project: String, dest: String, remove_from_vault: bool) {
    job(app, "extract", move |v, emit| {
        let n = v.extract(&project, Path::new(&dest), &mut |p| emit(json!(p))).map_err(e)?;
        if remove_from_vault {
            v.remove_project(&project).map_err(e)?;
            v.gc().map_err(e)?;
        }
        Ok(json!({ "files": n, "dest": dest }))
    });
}

#[tauri::command]
pub async fn pvault_remove(project: String) -> CmdResult<Value> {
    vault_call(move |v| {
        let v = open_vault(v)?;
        v.remove_project(&project).map_err(e)?;
        Ok(json!({ "chunks_dropped": v.gc().map_err(e)? }))
    })
    .await
}

#[tauri::command]
pub fn pvault_verify(app: AppHandle) {
    job(app, "verify", |v, _| Ok(json!(v.verify().map_err(e)?)));
}

/// Mirror the vault file to `dest` (block delta, atomic replace). The vault
/// is closed for the copy so its volume is clean on disk, then reopened
/// (locked again if it is encrypted).
#[tauri::command]
pub fn pvault_mirror(app: AppHandle, dest: String) {
    let a2 = app.clone();
    let _ = worker().lock().unwrap().send(Box::new(move |slot| {
        let r = (|| -> CmdResult<Value> {
            let src = slot.as_ref().ok_or("no vault is open")?.path().to_path_buf();
            *slot = None;
            let rep = mn_projvault::mirror::mirror(&src, Path::new(&dest), &mut |done, total| {
                let _ = a2.emit("vault://progress", json!({ "job": "mirror", "progress": { "bytes": done, "total_bytes": total } }));
            });
            *slot = Some(Vault::open(&src, true).map_err(e)?);
            Ok(json!(rep.map_err(e)?))
        })();
        let _ = app.emit("vault://done", json!({ "job": "mirror", "ok": r.as_ref().ok(), "error": r.as_ref().err() }));
    }));
}

#[tauri::command]
pub async fn enclave_status() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        let s = enclave_slot().lock().unwrap();
        match &*s {
            Some(en) => match en.lock().unwrap().status() {
                Ok(st) => json!(st),
                Err(err) => json!({ "running": false, "error": err.to_string() }),
            },
            None => match mn_enclave::Config::detect() {
                Ok(_) => json!({ "running": false, "available": true }),
                Err(x) => json!({ "running": false, "available": false, "reason": x.to_string() }),
            },
        }
    })
    .await
    .unwrap_or(json!({ "running": false }))
}

/// Power the key VM off (vaults whose key it held lock).
#[tauri::command]
pub async fn enclave_stop() -> CmdResult<()> {
    if let Some(en) = enclave_slot().lock().unwrap().take() {
        en.lock().unwrap().power_off();
    }
    vault_call(|v| {
        if let Some(v) = v.as_mut() {
            if v.header().crypto.as_ref().is_some_and(|c| c.key == "enclave") {
                v.lock();
            }
        }
        Ok(())
    })
    .await
}
