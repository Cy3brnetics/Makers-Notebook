//! Volumes and networks (with sizes and users), and volume backup/restore.
//!
//! Backup and restore use a temporary helper container (no network,
//! removed afterwards, also on failure). For a backup it is created but
//! never started: the engine's archive API (`GET /containers/{id}/archive`)
//! reads the volume, mounted read-only. For a restore the archive is put
//! into the helper and the helper runs `tar -xpf` as root, because the
//! engine's archive upload does not keep file ownership.

use crate::containers::list_raw;
use crate::engine::{Engine, JSON_CAP, SMALL_CAP};
use crate::error::{Result, SquirrelError};
use crate::http::{enc, query, Method, ReqBody, Request};
use crate::model::{first_name, labels, s};
use crate::time::{now_s, rfc3339_to_unix, unix_to_rfc3339};
use crate::validate;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const HELPER_IMAGE: &str = "cgr.dev/chainguard/wolfi-base:latest";
pub const HELPER_LABEL: &str = "dev.makersnotebook.squirrel";

#[derive(Debug, Clone, Serialize)]
pub struct VolumeRow {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub created: Option<i64>,
    pub labels: BTreeMap<String, String>,
    pub scope: String,
    pub size: Option<i64>,
    pub ref_count: Option<i64>,
    pub users: Vec<String>,
    pub compose_project: Option<String>,
    pub anonymous: bool,
}

fn volume_users(containers: &[Value]) -> BTreeMap<String, Vec<String>> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in containers {
        let name = first_name(c.get("Names"));
        for mt in c.get("Mounts").and_then(Value::as_array).into_iter().flatten() {
            if mt.get("Type").and_then(Value::as_str) == Some("volume") {
                if let Some(n) = mt.get("Name").and_then(Value::as_str) {
                    m.entry(n.to_string()).or_default().push(name.clone());
                }
            }
        }
    }
    for v in m.values_mut() {
        v.sort();
        v.dedup();
    }
    m
}

pub async fn df(engine: &Engine) -> Result<Value> {
    engine.get_json("/system/df", JSON_CAP).await
}

pub async fn volumes(engine: &Engine, sizes: bool) -> Result<Vec<VolumeRow>> {
    let v: Value = engine.get_json("/volumes", JSON_CAP).await?;
    let containers = list_raw(engine, true).await?;
    let users = volume_users(&containers);
    let mut usage: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    if sizes {
        if let Ok(d) = df(engine).await {
            for vol in d.get("Volumes").and_then(Value::as_array).into_iter().flatten() {
                let size = vol.pointer("/UsageData/Size").and_then(Value::as_i64).unwrap_or(-1);
                let rc = vol.pointer("/UsageData/RefCount").and_then(Value::as_i64).unwrap_or(-1);
                usage.insert(s(vol, "/Name"), (size, rc));
            }
        }
    }
    let mut rows: Vec<VolumeRow> = v
        .get("Volumes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|x| {
            let name = s(x, "/Name");
            let lbl = labels(x.get("Labels"));
            let u = usage.get(&name);
            VolumeRow {
                driver: s(x, "/Driver"),
                mountpoint: s(x, "/Mountpoint"),
                created: rfc3339_to_unix(&s(x, "/CreatedAt")),
                scope: s(x, "/Scope"),
                size: u.map(|u| u.0).filter(|s| *s >= 0),
                ref_count: u.map(|u| u.1).filter(|s| *s >= 0),
                users: users.get(&name).cloned().unwrap_or_default(),
                compose_project: lbl.get("com.docker.compose.project").cloned(),
                anonymous: name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) && lbl.is_empty(),
                labels: lbl,
                name,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

fn label_map(l: &BTreeMap<String, String>) -> Result<Value> {
    let mut m = serde_json::Map::new();
    for (k, v) in l {
        m.insert(validate::label_key(k)?.to_string(), json!(validate::label_value(v)?));
    }
    Ok(Value::Object(m))
}

pub async fn volume_create(engine: &Engine, name: &str, driver: Option<&str>, lbl: &BTreeMap<String, String>) -> Result<Value> {
    let name = validate::volume_name(name)?;
    let driver = validate::driver(driver.unwrap_or("local"))?;
    let v: Value = engine.post_json("/volumes/create", &json!({"Name": name, "Driver": driver, "Labels": label_map(lbl)?}), SMALL_CAP).await?;
    Ok(json!({"name": s(&v, "/Name"), "driver": s(&v, "/Driver"), "mountpoint": s(&v, "/Mountpoint"), "labels": v.get("Labels").cloned().unwrap_or(Value::Null)}))
}

pub async fn volume_exists(engine: &Engine, name: &str) -> Result<bool> {
    let name = validate::volume_name(name)?;
    match engine.get_json::<Value>(&format!("/volumes/{name}"), SMALL_CAP).await {
        Ok(_) => Ok(true),
        Err(e) if e.is_not_found() => Ok(false),
        Err(e) => Err(e),
    }
}

pub async fn volume_remove(engine: &Engine, name: &str) -> Result<()> {
    let name = validate::volume_name(name)?;
    let users = volume_users(&list_raw(engine, true).await?);
    if let Some(u) = users.get(name).filter(|u| !u.is_empty()) {
        return Err(SquirrelError::refused(format!("volume {name} is in use by {}; remove those containers first", u.join(", "))));
    }
    engine.delete(&format!("/volumes/{name}?{}", query(&[("force", "0")]))).await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkRow {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub driver: String,
    pub scope: String,
    pub internal: bool,
    pub created: Option<i64>,
    pub labels: BTreeMap<String, String>,
    pub subnets: Vec<String>,
    pub users: Vec<String>,
    pub builtin: bool,
    pub compose_project: Option<String>,
}

pub fn is_builtin_network(name: &str) -> bool {
    matches!(name, "bridge" | "host" | "none" | "ingress" | "docker_gwbridge" | "podman")
}

fn network_users(containers: &[Value]) -> BTreeMap<String, Vec<String>> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in containers {
        let name = first_name(c.get("Names"));
        if let Some(n) = c.pointer("/NetworkSettings/Networks").and_then(Value::as_object) {
            for (net, info) in n {
                m.entry(net.clone()).or_default().push(name.clone());
                if let Some(id) = info.get("NetworkID").and_then(Value::as_str).filter(|i| i.len() > 1) {
                    m.entry(id.to_string()).or_default().push(name.clone());
                }
            }
        }
    }
    for v in m.values_mut() {
        v.sort();
        v.dedup();
    }
    m
}

pub async fn networks(engine: &Engine) -> Result<Vec<NetworkRow>> {
    let nets: Vec<Value> = engine.get_json("/networks", JSON_CAP).await?;
    let users = network_users(&list_raw(engine, true).await?);
    let mut rows: Vec<NetworkRow> = nets
        .iter()
        .map(|n| {
            let id = s(n, "/Id");
            let name = s(n, "/Name");
            let lbl = labels(n.get("Labels"));
            let mut u: Vec<String> = users.get(&name).cloned().unwrap_or_default();
            u.extend(users.get(&id).cloned().unwrap_or_default());
            u.sort();
            u.dedup();
            NetworkRow {
                short_id: id.chars().take(12).collect(),
                driver: s(n, "/Driver"),
                scope: s(n, "/Scope"),
                internal: n.get("Internal").and_then(Value::as_bool).unwrap_or(false),
                created: rfc3339_to_unix(&s(n, "/Created")),
                subnets: n.pointer("/IPAM/Config").and_then(Value::as_array).into_iter().flatten().filter_map(|c| c.get("Subnet").and_then(Value::as_str).map(str::to_string)).collect(),
                users: u,
                builtin: is_builtin_network(&name),
                compose_project: lbl.get("com.docker.compose.project").cloned(),
                labels: lbl,
                name,
                id,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

pub async fn network_create(engine: &Engine, name: &str, driver: Option<&str>, internal: bool, lbl: &BTreeMap<String, String>) -> Result<Value> {
    let name = validate::network_ref(name)?;
    let driver = validate::driver(driver.unwrap_or("bridge"))?;
    let v: Value = engine.post_json("/networks/create", &json!({"Name": name, "Driver": driver, "Internal": internal, "Attachable": false, "CheckDuplicate": true, "Labels": label_map(lbl)?}), SMALL_CAP).await?;
    Ok(json!({"id": s(&v, "/Id"), "name": name}))
}

pub async fn network_remove(engine: &Engine, id: &str) -> Result<()> {
    let id = validate::network_ref(id)?;
    let rows = networks(engine).await?;
    if let Some(n) = rows.iter().find(|n| n.id == id || n.name == id || (id.len() >= 12 && n.id.starts_with(id))) {
        if n.builtin {
            return Err(SquirrelError::refused(format!("{} is a built-in network and cannot be removed", n.name)));
        }
        if !n.users.is_empty() {
            return Err(SquirrelError::refused(format!("network {} is in use by {}", n.name, n.users.join(", "))));
        }
    }
    engine.delete(&format!("/networks/{id}")).await?;
    Ok(())
}

// ---------------------------------------------------------------- backup

async fn helper_create(engine: &Engine, image: &str, volume: &str, read_only: bool, cmd: &[&str]) -> Result<String> {
    let image = validate::image_ref(image)?;
    match engine.get_json::<Value>(&format!("/images/{}/json", enc(image)), SMALL_CAP).await {
        Ok(_) => {}
        Err(e) if e.is_not_found() => return Err(SquirrelError::refused(format!("the helper image {image} is not on this host; pull it in Images first"))),
        Err(e) => return Err(e),
    }
    let name = format!("mn-squirrel-helper-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let body = json!({
        "Image": image,
        "Cmd": cmd,
        "User": "0:0",
        "Labels": {HELPER_LABEL: "helper"},
        "NetworkDisabled": true,
        "HostConfig": {"NetworkMode": "none", "Mounts": [{"Type": "volume", "Source": volume, "Target": "/volume", "ReadOnly": read_only}]}
    });
    let v: Value = engine.post_json(&format!("/containers/create?{}", query(&[("name", &name)])), &body, SMALL_CAP).await?;
    let id = s(&v, "/Id");
    validate::container_ref(&id)?;
    Ok(id)
}

async fn helper_remove(engine: &Engine, id: &str) {
    let _ = engine.delete(&format!("/containers/{id}?{}", query(&[("v", "0"), ("force", "1")]))).await;
}

fn stamp() -> String {
    unix_to_rfc3339(now_s()).replace([':', '-'], "").replace('T', "-").trim_end_matches('Z').to_string()
}

/// Back up `volume` to `<dest_dir>/<volume>-<time>.tar.zst` plus a JSON
/// manifest. `progress(bytes)` as the archive streams.
pub async fn backup(engine: &Engine, host: &str, volume: &str, dest_dir: &Path, helper_image: Option<&str>, progress: impl Fn(u64)) -> Result<Value> {
    let volume = validate::volume_name(volume)?;
    validate::local_path(&dest_dir.to_string_lossy())?;
    if !dest_dir.is_dir() {
        return Err(SquirrelError::invalid(format!("{} is not a folder", dest_dir.display())));
    }
    let path = dest_dir.join(format!("{volume}-{}.tar.zst", stamp()));
    if path.exists() {
        return Err(SquirrelError::refused(format!("{} already exists", path.display())));
    }
    let id = helper_create(engine, helper_image.unwrap_or(HELPER_IMAGE), volume, true, &["true"]).await?;
    let res = backup_stream(engine, &id, &path, progress).await;
    helper_remove(engine, &id).await;
    let (tar_bytes, sha) = match res {
        Ok(x) => x,
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
    };
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let manifest = json!({"format": "tar+zstd", "volume": volume, "host": host, "created": unix_to_rfc3339(now_s()), "tar_bytes": tar_bytes, "bytes": bytes, "sha256": sha, "root": "volume/", "tool": "Maker's Notebook Squirrel"});
    std::fs::write(PathBuf::from(format!("{}.json", path.display())), serde_json::to_vec_pretty(&manifest)?)?;
    Ok(json!({"path": path, "bytes": bytes, "tar_bytes": tar_bytes, "sha256": sha}))
}

async fn backup_stream(engine: &Engine, id: &str, path: &Path, progress: impl Fn(u64)) -> Result<(u64, String)> {
    let mut resp = engine.call(Request::new(Method::Get, format!("/containers/{id}/archive?{}", query(&[("path", "/volume")])))).await?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
    let p2 = path.to_path_buf();
    let writer = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let f = std::fs::File::create(&p2)?;
        let mut enc = zstd::Encoder::new(f, 6)?;
        while let Ok(c) = rx.recv() {
            enc.write_all(&c)?;
        }
        enc.finish()?.sync_all()?;
        Ok(())
    });
    let mut n = 0u64;
    let mut send_err = None;
    while let Some(c) = resp.chunk().await? {
        n += c.len() as u64;
        progress(n);
        if tx.send(c).is_err() {
            send_err = Some(());
            break;
        }
    }
    drop(tx);
    writer.await.map_err(|e| SquirrelError::Other(e.to_string()))??;
    if send_err.is_some() {
        return Err(SquirrelError::Other("writing the backup failed".into()));
    }
    let p3 = path.to_path_buf();
    let sha = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut h = Sha256::new();
        let mut f = std::fs::File::open(p3)?;
        std::io::copy(&mut f, &mut h)?;
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    })
    .await
    .map_err(|e| SquirrelError::Other(e.to_string()))??;
    Ok((n, sha))
}

/// Put the backup tar into the helper as `/mn-squirrel-restore.tar`, start
/// it (it runs `tar -xpf` as root with no network) and wait for it. The
/// engine's archive upload alone would not keep file ownership.
async fn restore_run(engine: &Engine, id: &str, tar_path: &Path, tar_bytes: u64) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let mut h = tar::Header::new_gnu();
    h.set_path("mn-squirrel-restore.tar").map_err(|e| SquirrelError::Other(e.to_string()))?;
    h.set_size(tar_bytes);
    h.set_mode(0o600);
    h.set_uid(0);
    h.set_gid(0);
    h.set_mtime(now_s().max(0) as u64);
    h.set_cksum();
    let pad = (512 - (tar_bytes % 512) as usize) % 512;
    let file = tokio::fs::File::open(tar_path).await?;
    let reader = std::io::Cursor::new(h.as_bytes().to_vec()).chain(file).chain(std::io::Cursor::new(vec![0u8; pad + 1024]));
    engine
        .call(Request::new(Method::Put, format!("/containers/{id}/archive?{}", query(&[("path", "/")]))).body(ReqBody::Stream { content_type: "application/x-tar".into(), reader: Box::new(reader) }))
        .await?;
    engine.post_empty(&format!("/containers/{id}/start")).await?;
    let wait = async {
        let resp = engine.call(Request::new(Method::Post, format!("/containers/{id}/wait"))).await?;
        let v: Value = resp.json(SMALL_CAP).await?;
        Ok::<_, SquirrelError>(v)
    };
    let v = tokio::time::timeout(std::time::Duration::from_secs(6 * 3600), wait).await.map_err(|_| SquirrelError::Timeout("restore".into()))??;
    let code = v.get("StatusCode").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        return Err(SquirrelError::Other(format!("extracting the archive in the helper failed (exit code {code})")));
    }
    Ok(())
}

/// Restore a `.tar.zst` made by [`backup`] into `volume`. The caller must
/// have checked (and confirmed) whether the volume exists.
pub async fn restore(engine: &Engine, archive: &Path, volume: &str, create: bool, helper_image: Option<&str>, progress: impl Fn(u64)) -> Result<Value> {
    let volume = validate::volume_name(volume)?;
    validate::local_path(&archive.to_string_lossy())?;
    if !archive.is_file() {
        return Err(SquirrelError::invalid(format!("{} is not a file", archive.display())));
    }
    // Verify against the manifest when there is one.
    let manifest_path = PathBuf::from(format!("{}.json", archive.display()));
    if let Ok(t) = std::fs::read_to_string(&manifest_path) {
        if let Some(want) = serde_json::from_str::<Value>(&t).ok().and_then(|m| m.get("sha256").and_then(Value::as_str).map(str::to_string)) {
            let a = archive.to_path_buf();
            let got = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
                let mut h = Sha256::new();
                std::io::copy(&mut std::fs::File::open(a)?, &mut h)?;
                Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
            })
            .await
            .map_err(|e| SquirrelError::Other(e.to_string()))??;
            if got != want {
                return Err(SquirrelError::refused("the archive does not match its manifest's sha256; refusing to restore"));
            }
        }
    }
    let tmp = std::env::temp_dir().join(format!("mn-squirrel-restore-{}.tar", uuid::Uuid::new_v4().simple()));
    let (a, t2) = (archive.to_path_buf(), tmp.clone());
    let tar_bytes = tokio::task::spawn_blocking(move || -> std::io::Result<u64> {
        let mut dec = zstd::Decoder::new(std::fs::File::open(a)?)?;
        let mut out = std::fs::File::create(&t2)?;
        std::io::copy(&mut dec, &mut out)
    })
    .await
    .map_err(|e| SquirrelError::Other(e.to_string()))??;
    let result = async {
        if create {
            let mut l = BTreeMap::new();
            l.insert(HELPER_LABEL.to_string(), "restored".to_string());
            volume_create(engine, volume, None, &l).await?;
        }
        let id = helper_create(engine, helper_image.unwrap_or(HELPER_IMAGE), volume, false, &["tar", "-xpf", "/mn-squirrel-restore.tar", "-C", "/"]).await?;
        let r = restore_run(engine, &id, &tmp, tar_bytes).await;
        helper_remove(engine, &id).await;
        r?;
        progress(tar_bytes);
        Ok::<_, SquirrelError>(())
    }
    .await;
    let _ = std::fs::remove_file(&tmp);
    result?;
    Ok(json!({"volume": volume, "tar_bytes": tar_bytes, "created": create}))
}
