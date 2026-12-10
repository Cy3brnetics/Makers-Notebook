//! Containers: list (with inspect for uptime, restart policy, health),
//! inspect, lifecycle actions, logs (one-shot and follow), stats, top,
//! exec on a hijacked API stream (works over every transport), shell
//! discovery without running anything, and copy-out.

use crate::engine::{Engine, JSON_CAP, SMALL_CAP};
use crate::error::{Result, SquirrelError};
use crate::http::{enc, query, Method, Request};
use crate::model::{container_row, ContainerRow};
use crate::mux::{LineSplitter, LogLine, MuxDecoder, StreamKind};
use crate::stats::{sample, StatsSample};
use crate::validate;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

const CONCURRENCY: usize = 8;

/// Run `f` over items with bounded concurrency, keeping input order.
pub async fn bounded<T, R, F, Fut>(items: Vec<T>, f: F) -> Vec<R>
where
    T: Send + 'static,
    R: Send + 'static,
    F: Fn(T) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = R> + Send + 'static,
{
    let f = Arc::new(f);
    let sem = Arc::new(tokio::sync::Semaphore::new(CONCURRENCY));
    let mut set = tokio::task::JoinSet::new();
    let n = items.len();
    for (i, it) in items.into_iter().enumerate() {
        let (f, sem) = (f.clone(), sem.clone());
        set.spawn(async move {
            let _p = sem.acquire_owned().await;
            (i, f(it).await)
        });
    }
    let mut out: Vec<Option<R>> = (0..n).map(|_| None).collect();
    while let Some(r) = set.join_next().await {
        if let Ok((i, v)) = r {
            out[i] = Some(v);
        }
    }
    out.into_iter().flatten().collect()
}

pub async fn list_raw(engine: &Engine, all: bool) -> Result<Vec<Value>> {
    let path = format!("/containers/json?{}", query(&[("all", if all { "1" } else { "0" })]));
    engine.get_json(&path, JSON_CAP).await
}

pub async fn inspect(engine: &Engine, id: &str) -> Result<Value> {
    let id = validate::container_ref(id)?;
    engine.get_json(&format!("/containers/{id}/json"), JSON_CAP).await
}

pub async fn list_rows(engine: &Arc<Engine>, all: bool) -> Result<Vec<ContainerRow>> {
    let raw = list_raw(engine, all).await?;
    let e = engine.clone();
    let inspected = bounded(raw.clone(), move |c: Value| {
        let e = e.clone();
        async move {
            let id = c.get("Id").and_then(Value::as_str).unwrap_or("").to_string();
            inspect(&e, &id).await.ok()
        }
    })
    .await;
    let mut rows: Vec<ContainerRow> = raw.iter().zip(inspected.iter()).map(|(l, i)| container_row(l, i.as_ref())).collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

pub async fn action(engine: &Engine, id: &str, action: &str, signal: Option<&str>, timeout_s: Option<u32>) -> Result<()> {
    let id = validate::container_ref(id)?;
    let path = match action {
        "start" | "pause" | "unpause" => format!("/containers/{id}/{action}"),
        "stop" | "restart" => match timeout_s {
            Some(t) => format!("/containers/{id}/{action}?{}", query(&[("t", &t.min(600).to_string())])),
            None => format!("/containers/{id}/{action}"),
        },
        "kill" => match signal {
            Some(s) => format!("/containers/{id}/kill?{}", query(&[("signal", validate::signal(s)?)])),
            None => format!("/containers/{id}/kill"),
        },
        other => return Err(SquirrelError::invalid(format!("unknown container action {other}"))),
    };
    // Stopping waits for the container's grace period.
    let resp = engine.call(Request::new(Method::Post, path)).await?;
    let _ = resp.bytes(SMALL_CAP).await;
    Ok(())
}

pub async fn remove(engine: &Engine, id: &str, volumes: bool, force: bool) -> Result<()> {
    let id = validate::container_ref(id)?;
    engine.delete(&format!("/containers/{id}?{}", query(&[("v", if volumes { "1" } else { "0" }), ("force", if force { "1" } else { "0" })]))).await?;
    Ok(())
}

pub async fn rename(engine: &Engine, id: &str, name: &str) -> Result<()> {
    let id = validate::container_ref(id)?;
    let name = validate::container_name(name)?;
    engine.post_empty(&format!("/containers/{id}/rename?{}", query(&[("name", name)]))).await
}

pub async fn top(engine: &Engine, id: &str) -> Result<Value> {
    let id = validate::container_ref(id)?;
    let v: Value = engine.get_json(&format!("/containers/{id}/top"), SMALL_CAP).await?;
    Ok(json!({ "titles": v.get("Titles").cloned().unwrap_or(json!([])), "processes": v.get("Processes").cloned().unwrap_or(json!([])) }))
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct LogOpts {
    pub tail: Option<u64>,
    pub since: Option<String>,
    pub until: Option<String>,
    #[serde(default)]
    pub timestamps: bool,
    pub grep: Option<String>,
}

fn logs_path(id: &str, o: &LogOpts, follow: bool, default_tail: Option<u64>) -> Result<String> {
    let tail = validate::tail(o.tail.or(default_tail));
    let mut q: Vec<(&str, String)> = vec![("stdout", "1".into()), ("stderr", "1".into()), ("timestamps", if o.timestamps { "1" } else { "0" }.into()), ("tail", tail), ("follow", if follow { "1" } else { "0" }.into())];
    if let Some(s) = o.since.as_deref().filter(|s| !s.is_empty()) {
        q.push(("since", validate::since(s)?.to_string()));
    }
    if let Some(s) = o.until.as_deref().filter(|s| !s.is_empty()) {
        q.push(("until", validate::since(s)?.to_string()));
    }
    let pairs: Vec<(&str, &str)> = q.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Ok(format!("/containers/{id}/logs?{}", query(&pairs)))
}

/// Decodes a logs body (multiplexed or raw TTY) into lines.
pub struct LogDecoder {
    mux: Option<MuxDecoder>,
    lines: LineSplitter,
}

impl LogDecoder {
    pub fn new(tty: bool, timestamps: bool) -> Self {
        LogDecoder { mux: if tty { None } else { Some(MuxDecoder::new(16 << 20)) }, lines: LineSplitter::new(timestamps, 64 * 1024) }
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<LogLine>> {
        match &mut self.mux {
            None => Ok(self.lines.push(StreamKind::Stdout, bytes)),
            Some(m) => {
                let mut out = Vec::new();
                for f in m.push(bytes)? {
                    out.extend(self.lines.push(f.stream, &f.data));
                }
                Ok(out)
            }
        }
    }
    pub fn finish(&mut self) -> Vec<LogLine> {
        self.lines.finish()
    }
}

fn grep_ok(grep: &Option<String>, l: &LogLine) -> bool {
    match grep.as_deref().filter(|g| !g.is_empty()) {
        None => true,
        Some(g) => l.text.to_lowercase().contains(&g.to_lowercase()),
    }
}

const LOG_CAP: usize = 64 << 20;

/// One-shot logs (default tail 1000 lines), filtered by `grep`.
pub async fn logs(engine: &Engine, id: &str, o: &LogOpts) -> Result<Vec<LogLine>> {
    logs_with_default(engine, id, o, Some(1000)).await
}

pub async fn logs_with_default(engine: &Engine, id: &str, o: &LogOpts, default_tail: Option<u64>) -> Result<Vec<LogLine>> {
    let id = validate::container_ref(id)?;
    let tty = inspect(engine, id).await?.pointer("/Config/Tty").and_then(Value::as_bool).unwrap_or(false);
    let mut resp = engine.call(Request::new(Method::Get, logs_path(id, o, false, default_tail)?)).await?;
    let mut d = LogDecoder::new(tty, o.timestamps);
    let mut out = Vec::new();
    let mut total = 0;
    let read = async {
        while let Some(c) = resp.chunk().await? {
            total += c.len();
            if total > LOG_CAP {
                return Err(SquirrelError::TooLarge { what: "logs (ask for fewer lines)".into(), limit: LOG_CAP });
            }
            out.extend(d.push(&c)?.into_iter().filter(|l| grep_ok(&o.grep, l)));
        }
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(120), read).await.map_err(|_| SquirrelError::Timeout("reading logs".into()))??;
    out.extend(d.finish().into_iter().filter(|l| grep_ok(&o.grep, l)));
    Ok(out)
}

/// Follow logs; `on_lines` gets batches until the engine ends the stream.
pub async fn follow_logs(engine: &Engine, id: &str, o: &LogOpts, on_lines: impl Fn(Vec<LogLine>)) -> Result<()> {
    let id = validate::container_ref(id)?;
    let tty = inspect(engine, id).await?.pointer("/Config/Tty").and_then(Value::as_bool).unwrap_or(false);
    let mut resp = engine.call(Request::new(Method::Get, logs_path(id, o, true, Some(200))?)).await?;
    let mut d = LogDecoder::new(tty, o.timestamps);
    while let Some(c) = resp.chunk().await? {
        let lines: Vec<LogLine> = d.push(&c)?.into_iter().filter(|l| grep_ok(&o.grep, l)).collect();
        if !lines.is_empty() {
            on_lines(lines);
        }
    }
    let rest = d.finish();
    if !rest.is_empty() {
        on_lines(rest);
    }
    Ok(())
}

/// One stats reading (the engine fills `precpu_stats`, so CPU % is real).
pub async fn stats_one(engine: &Engine, id: &str, name: &str) -> Result<StatsSample> {
    let id = validate::container_ref(id)?;
    let v: Value = engine.get_json(&format!("/containers/{id}/stats?{}", query(&[("stream", "false")])), SMALL_CAP).await?;
    Ok(sample(id, name, &v))
}

pub const SHELLS: &[&str] = &["/bin/bash", "/bin/zsh", "/bin/ash", "/bin/sh", "/busybox/sh"];

/// Does `path` exist in the container? (`HEAD …/archive`; runs nothing.)
pub async fn path_stat(engine: &Engine, id: &str, path: &str) -> Result<Option<Value>> {
    let id = validate::container_ref(id)?;
    let path = validate::container_path(path)?;
    let resp = engine.request(Request::new(Method::Head, format!("/containers/{id}/archive?{}", query(&[("path", path)])))).await?;
    if resp.status == 404 {
        return Ok(None);
    }
    let resp = resp.error_for_status().await?;
    use base64::Engine as _;
    let stat = resp.header("X-Docker-Container-Path-Stat").and_then(|h| base64::engine::general_purpose::STANDARD.decode(h).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or(json!({}));
    Ok(Some(stat))
}

/// The shells this container's filesystem has, best first.
pub async fn shells(engine: &Engine, id: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for s in SHELLS {
        if path_stat(engine, id, s).await?.is_some() {
            out.push(s.to_string());
        }
    }
    Ok(out)
}

/// An interactive exec: a TTY in the container, bytes both ways.
pub struct ExecSession {
    pub exec_id: String,
    engine: Arc<Engine>,
    tx: mpsc::Sender<Vec<u8>>,
    reader: tokio::task::JoinHandle<()>,
    writer: tokio::task::JoinHandle<()>,
}

impl ExecSession {
    /// `on_output(Some(bytes))` for output, `on_output(None)` once when it ends.
    pub async fn open(engine: Arc<Engine>, id: &str, shell: &str, cols: u16, rows: u16, user: Option<&str>, on_output: impl Fn(Option<Vec<u8>>) + Send + 'static) -> Result<ExecSession> {
        let id = validate::container_ref(id)?;
        let shell = validate::shell(shell)?;
        let mut body = json!({"AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "Tty": true, "Cmd": [shell], "Env": ["TERM=xterm-256color"], "ConsoleSize": [rows, cols]});
        if let Some(u) = user.filter(|u| !u.is_empty()) {
            if !u.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b':')) {
                return Err(SquirrelError::invalid("bad exec user"));
            }
            body["User"] = json!(u);
        }
        let created: Value = engine.post_json(&format!("/containers/{id}/exec"), &body, SMALL_CAP).await?;
        let exec_id = validate::exec_id(created.get("Id").and_then(Value::as_str).unwrap_or(""))?.to_string();
        let resp = engine.request(Request::new(Method::Post, format!("/exec/{exec_id}/start")).json(&json!({"Detach": false, "Tty": true})).upgrade()).await?.error_for_status().await?;
        let raw = resp.upgraded()?;
        let (mut rd, mut wr) = tokio::io::split(raw);
        let reader = tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match rd.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => on_output(Some(buf[..n].to_vec())),
                }
            }
            on_output(None);
        });
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(256);
        let writer = tokio::spawn(async move {
            while let Some(d) = rx.recv().await {
                if wr.write_all(&d).await.is_err() || wr.flush().await.is_err() {
                    break;
                }
            }
            let _ = wr.shutdown().await;
        });
        let s = ExecSession { exec_id, engine, tx, reader, writer };
        let _ = s.resize(cols, rows).await;
        Ok(s)
    }

    pub async fn write(&self, data: &[u8]) -> Result<()> {
        self.tx.send(data.to_vec()).await.map_err(|_| SquirrelError::Other("the shell has ended".into()))
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let path = format!("/exec/{}/resize?{}", self.exec_id, query(&[("h", &rows.max(1).to_string()), ("w", &cols.max(1).to_string())]));
        self.engine.post_empty(&path).await
    }

    pub async fn exit_code(&self) -> Option<i64> {
        let v: Value = self.engine.get_json(&format!("/exec/{}/json", self.exec_id), SMALL_CAP).await.ok()?;
        v.get("ExitCode").and_then(Value::as_i64)
    }

    pub fn close(&self) {
        self.writer.abort();
        self.reader.abort();
    }
}

impl Drop for ExecSession {
    fn drop(&mut self) {
        self.close();
    }
}

const COPY_CAP: u64 = 8 << 30;

/// Copy a file or folder out of a container to `dest` (a regular file is
/// written as itself; anything else as a tar archive).
pub async fn copy_out(engine: &Engine, id: &str, container_path: &str, dest: &Path, overwrite: bool) -> Result<Value> {
    let id = validate::container_ref(id)?;
    let cpath = validate::container_path(container_path)?;
    validate::local_path(&dest.to_string_lossy())?;
    if dest.exists() && !overwrite {
        return Err(SquirrelError::refused(format!("{} already exists", dest.display())));
    }
    let dir = dest.parent().ok_or_else(|| SquirrelError::invalid("no parent folder"))?;
    if !dir.is_dir() {
        return Err(SquirrelError::invalid(format!("{} is not a folder", dir.display())));
    }
    let mut resp = engine.call(Request::new(Method::Get, format!("/containers/{id}/archive?path={}", enc(cpath)))).await?;
    let tmp = dir.join(format!(".mn-squirrel-copy-{}.tar", uuid::Uuid::new_v4()));
    let mut f = tokio::fs::File::create(&tmp).await?;
    let mut n: u64 = 0;
    let res: Result<()> = async {
        while let Some(c) = resp.chunk().await? {
            n += c.len() as u64;
            if n > COPY_CAP {
                return Err(SquirrelError::TooLarge { what: "copy".into(), limit: COPY_CAP as usize });
            }
            f.write_all(&c).await?;
        }
        f.flush().await?;
        Ok(())
    }
    .await;
    drop(f);
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // A single regular file comes out as itself.
    let tmp2 = tmp.clone();
    let dest2 = dest.to_path_buf();
    let kind = tokio::task::spawn_blocking(move || -> Result<&'static str> {
        let count = {
            let mut a = tar::Archive::new(std::fs::File::open(&tmp2)?);
            a.entries()?.count()
        };
        if count == 1 {
            let mut a = tar::Archive::new(std::fs::File::open(&tmp2)?);
            if let Some(mut e) = a.entries()?.next().transpose()? {
                if e.header().entry_type().is_file() {
                    let mut out = std::fs::File::create(&dest2)?;
                    std::io::copy(&mut e, &mut out)?;
                    let _ = std::fs::remove_file(&tmp2);
                    return Ok("file");
                }
            }
        }
        std::fs::rename(&tmp2, &dest2)?;
        Ok("tar")
    })
    .await
    .map_err(|e| SquirrelError::Other(e.to_string()))??;
    let bytes = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    Ok(json!({"path": dest, "bytes": bytes, "kind": kind}))
}
