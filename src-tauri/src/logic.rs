//! Phase 10: logic analyzer. Open VCD / sigrok `.sr` / CSV captures, decode
//! UART, I2C, SPI and CAN natively (`mn-logic`), and capture from sigrok
//! hardware by running `sigrok-cli` as a separate program (roadmap §2.5 R9:
//! sigrok is GPL and is never linked into the app).

use super::{AppState, CmdResult};
use mn_logic::decode::{self, Ann, Decoder};
use mn_logic::{import, synth, Capture, Overview};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex};
use tauri::State;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
pub struct LogicState {
    caps: Mutex<HashMap<u64, Arc<Capture>>>,
    next: Mutex<u64>,
}

const MAX_EDGES: usize = 250_000;
const MAX_ANNS: usize = 100_000;

fn keep(s: &LogicState, c: Capture) -> (u64, Overview) {
    let o = mn_logic::overview(&c, MAX_EDGES);
    let id = {
        let mut n = s.next.lock().unwrap();
        *n += 1;
        *n
    };
    let mut g = s.caps.lock().unwrap();
    // Keep the last few captures only.
    if g.len() >= 4 {
        if let Some(&old) = g.keys().min() {
            g.remove(&old);
        }
    }
    g.insert(id, Arc::new(c));
    (id, o)
}

fn get(s: &LogicState, id: u64) -> CmdResult<Arc<Capture>> {
    s.caps.lock().unwrap().get(&id).cloned().ok_or_else(|| "that capture was closed; open it again".into())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

#[tauri::command]
pub async fn logic_open(path: String, rate: Option<f64>, state: State<'_, AppState>, s: State<'_, LogicState>) -> CmdResult<Value> {
    let full = super::resolve(&state.root()?, &path)?;
    let p2 = path.clone();
    let c = blocking(move || {
        let bytes = std::fs::read(&full).map_err(err)?;
        if p2.to_ascii_lowercase().ends_with(".csv") {
            import::csv(std::str::from_utf8(&bytes).map_err(err)?, rate).map_err(err)
        } else {
            import::read(&p2, &bytes).map_err(err)
        }
    })
    .await?;
    let (id, o) = keep(&s, c);
    Ok(json!({ "id": id, "path": path, "overview": o }))
}

#[tauri::command]
pub fn logic_demo(s: State<'_, LogicState>) -> Value {
    let (id, o) = keep(&s, synth::demo());
    json!({ "id": id, "path": null, "overview": o })
}

fn decode_all(c: &Capture, d: &Decoder) -> CmdResult<Vec<(String, Vec<Ann>)>> {
    let mut rows = decode::run(c, d)?;
    for (_, a) in rows.iter_mut() {
        a.truncate(MAX_ANNS);
    }
    Ok(rows)
}

#[tauri::command]
pub async fn logic_decode(id: u64, decoder: Decoder, s: State<'_, LogicState>) -> CmdResult<Value> {
    let c = get(&s, id)?;
    let rows = blocking(move || decode_all(&c, &decoder)).await?;
    Ok(json!(rows.into_iter().map(|(row, anns)| json!({ "row": row, "anns": anns })).collect::<Vec<_>>()))
}

/// Write the annotations of `decoders` as CSV to a project path.
#[tauri::command]
pub async fn logic_export(id: u64, decoders: Vec<Decoder>, out: String, state: State<'_, AppState>, s: State<'_, LogicState>) -> CmdResult<String> {
    let c = get(&s, id)?;
    let full = super::resolve(&state.root()?, &out)?;
    blocking(move || {
        let mut rows = Vec::new();
        for d in &decoders {
            rows.extend(decode_all(&c, d)?);
        }
        if let Some(dir) = full.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        std::fs::write(&full, decode::to_csv(c.samplerate, &rows)).map_err(err)
    })
    .await?;
    Ok(out)
}

fn sigrok() -> Command {
    Command::new(std::env::var("MN_SIGROK_CLI").unwrap_or_else(|_| "sigrok-cli".into()))
}

fn sigrok_missing(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "sigrok-cli is not installed. Install it from your package manager or sigrok.org; the app runs it as a separate program.".into()
    } else {
        e.to_string()
    }
}

/// `sigrok-cli --scan`: connected logic analyzers.
#[tauri::command]
pub async fn logic_scan() -> CmdResult<Vec<String>> {
    blocking(|| {
        let out = sigrok().arg("--scan").output().map_err(sigrok_missing)?;
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text.lines().filter(|l| l.contains(" - ")).map(|l| l.trim().to_string()).collect())
    })
    .await
}

/// Capture with `sigrok-cli` into `captures/<time>.vcd` in the project, then open it.
#[tauri::command]
pub async fn logic_capture(driver: String, samplerate: String, samples: u64, channels: Option<String>, state: State<'_, AppState>, s: State<'_, LogicState>) -> CmdResult<Value> {
    let ok = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || "_-:=.,/".contains(c));
    if !ok(&driver) || !ok(&samplerate) || channels.as_deref().is_some_and(|c| !c.is_empty() && !ok(c)) {
        return Err("driver, sample rate and channels may only contain letters, digits and _-:=.,/".into());
    }
    if samples == 0 || samples as usize > mn_logic::MAX_SAMPLES {
        return Err(format!("samples must be 1–{}", mn_logic::MAX_SAMPLES));
    }
    let root = state.root()?;
    let rel = format!("captures/capture-{}.vcd", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let full = super::resolve(&root, &rel)?;
    if let Some(d) = full.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let f2 = full.clone();
    let c = blocking(move || {
        let mut cmd = sigrok();
        cmd.args(["--driver", &driver, "--config", &format!("samplerate={samplerate}"), "--samples", &samples.to_string()]);
        if let Some(ch) = channels.filter(|c| !c.is_empty()) {
            cmd.args(["--channels", &ch]);
        }
        cmd.args(["--output-format", "vcd", "--output-file"]).arg(&f2);
        let out = cmd.output().map_err(sigrok_missing)?;
        if !out.status.success() {
            let e = String::from_utf8_lossy(&out.stderr);
            return Err(format!("sigrok-cli failed: {}", e.trim()));
        }
        let text = std::fs::read_to_string(&f2).map_err(err)?;
        import::vcd(&text).map_err(err)
    })
    .await?;
    let (id, o) = keep(&s, c);
    Ok(json!({ "id": id, "path": rel, "overview": o }))
}
