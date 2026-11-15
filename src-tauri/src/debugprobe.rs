//! Phase 10: debug probe studio. Register maps come from CMSIS-SVD files
//! (`mn-svd`); probe access (list, memory reads, reset, flash, RTT) runs the
//! `probe-rs` command-line tool as a separate program (`MN_PROBE_RS`
//! overrides the path). Flashing and reset change the target and need
//! `confirmed` from the UI.

use super::{AppState, CmdResult};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
pub struct ProbeState {
    rtt: Mutex<Option<Child>>,
}

fn probe_rs() -> Command {
    Command::new(std::env::var("MN_PROBE_RS").unwrap_or_else(|_| "probe-rs".into()))
}

fn missing(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "probe-rs is not installed (see probe.rs; `cargo install probe-rs-tools`). The app runs it as a separate program.".into()
    } else {
        e.to_string()
    }
}

fn check_chip(chip: &str) -> CmdResult<()> {
    if chip.is_empty() || !chip.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
        return Err("chip names use letters, digits, _ - and . (e.g. STM32F411CEUx, RP2040, nRF52840_xxAA)".into());
    }
    Ok(())
}

async fn run(args: Vec<String>) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out = probe_rs().args(&args).output().map_err(missing)?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            let e = String::from_utf8_lossy(&out.stderr);
            return Err(format!("probe-rs: {}", e.trim().lines().last().unwrap_or("failed")));
        }
        Ok(text)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn svd_load(path: String, state: State<'_, AppState>) -> CmdResult<mn_svd::Device> {
    let text = std::fs::read_to_string(super::resolve(&state.root()?, &path)?).map_err(err)?;
    mn_svd::parse(&text)
}

#[tauri::command]
pub async fn probe_list() -> CmdResult<Vec<String>> {
    let t = run(vec!["list".into()]).await?;
    Ok(t.lines().map(str::trim).filter(|l| l.starts_with('[') || l.contains("--")).map(str::to_string).collect())
}

/// Read `words` 32-bit words at `address`.
#[tauri::command]
pub async fn probe_read(chip: String, address: u64, words: u32) -> CmdResult<Vec<u32>> {
    check_chip(&chip)?;
    if words == 0 || words > 4096 {
        return Err("read 1–4096 words".into());
    }
    let t = run(vec!["read".into(), "--chip".into(), chip, "b32".into(), format!("0x{address:08x}"), words.to_string()]).await?;
    let v: Vec<u32> = t
        .split_whitespace()
        .filter(|w| !w.ends_with(':'))
        .filter_map(|w| u32::from_str_radix(w.trim_start_matches("0x").trim_start_matches("0X"), 16).ok())
        .collect();
    if v.len() < words as usize {
        return Err(format!("expected {words} words, got {}", v.len()));
    }
    Ok(v[..words as usize].to_vec())
}

#[tauri::command]
pub async fn probe_reset(chip: String, confirmed: bool) -> CmdResult<()> {
    check_chip(&chip)?;
    if !confirmed {
        return Err("resetting the target needs confirmation".into());
    }
    run(vec!["reset".into(), "--chip".into(), chip]).await.map(|_| ())
}

#[tauri::command]
pub async fn probe_flash(chip: String, path: String, confirmed: bool, state: State<'_, AppState>) -> CmdResult<String> {
    check_chip(&chip)?;
    if !confirmed {
        return Err("flashing overwrites the target's firmware; confirm it".into());
    }
    let full = super::resolve(&state.root()?, &path)?;
    let t = run(vec!["download".into(), "--chip".into(), chip, full.display().to_string()]).await?;
    Ok(t.lines().last().unwrap_or("done").to_string())
}

/// Attach and stream RTT output (`probe://rtt` lines) until `rtt_stop`.
#[tauri::command]
pub fn rtt_start(chip: String, elf: Option<String>, app: AppHandle, state: State<'_, AppState>, s: State<'_, ProbeState>) -> CmdResult<()> {
    check_chip(&chip)?;
    if let Some(mut old) = s.rtt.lock().unwrap().take() {
        let _ = old.kill();
    }
    let mut cmd = probe_rs();
    cmd.args(["attach", "--chip", &chip]);
    if let Some(e) = elf.filter(|e| !e.trim().is_empty()) {
        cmd.arg(super::resolve(&state.root()?, &e)?);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(missing)?;
    let out = child.stdout.take().unwrap();
    let errp = child.stderr.take().unwrap();
    *s.rtt.lock().unwrap() = Some(child);
    let a2 = app.clone();
    std::thread::spawn(move || {
        for l in BufReader::new(errp).lines().map_while(Result::ok) {
            let _ = a2.emit("probe://rtt", json!({ "line": l, "stderr": true }));
        }
    });
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = app.emit("probe://rtt", json!({ "line": l }));
        }
        let _ = app.emit("probe://rtt-closed", Value::Null);
    });
    Ok(())
}

#[tauri::command]
pub fn rtt_stop(s: State<'_, ProbeState>) {
    if let Some(mut c) = s.rtt.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}
