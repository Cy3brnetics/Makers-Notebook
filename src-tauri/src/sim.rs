//! Simulator lab tool: run firmware in Wokwi (cloud) or Renode (local) and
//! stream the simulated UART into the serial monitor and plotter.

use super::{keychain, AppState, CmdResult};
use mn_serial::SerialEvent;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

struct Run {
    child: Child,
    engine: String,
    started: Instant,
}

fn slot() -> &'static Mutex<Option<Run>> {
    static S: OnceLock<Mutex<Option<Run>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

fn emit_line(app: &AppHandle, text: String) {
    let plot = mn_serial::parse_plot_line(&text);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let _ = app.emit("serial://event", &SerialEvent::Line { text: text.clone(), plot, t });
    let _ = app.emit("sim://line", json!({ "text": text }));
}

#[tauri::command]
pub fn sim_info() -> Value {
    let have = |env: &str, bin: &str| std::env::var_os(env).map(PathBuf::from).or_else(|| std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(bin)).find(|f| f.is_file()))).is_some();
    json!({
        "wokwi": { "installed": have("MN_WOKWI_CLI", "wokwi-cli"), "token": std::env::var("WOKWI_CLI_TOKEN").is_ok() || keychain::get("wokwi").is_some(), "boards": mn_sim::wokwi::BOARDS.iter().map(|b| json!({ "id": b.0, "name": b.1 })).collect::<Vec<_>>() },
        "renode": { "installed": have("MN_RENODE", "renode"), "platforms": mn_sim::renode::PLATFORMS },
    })
}

#[tauri::command]
pub fn sim_set_token(token: Option<String>) -> CmdResult<()> {
    match token.filter(|t| !t.trim().is_empty()) {
        Some(t) => keychain::set("wokwi", t.trim()),
        None => keychain::delete("wokwi"),
    }
}

/// Start a simulation. `firmware` (.hex/.bin/.uf2) and `elf` are project paths.
#[allow(clippy::too_many_arguments)] // Tauri commands take their arguments flat.
#[tauri::command]
pub fn sim_start(app: AppHandle, engine: String, board: String, firmware: String, elf: Option<String>, timeout_s: u64, expect: Option<String>, state: State<'_, AppState>) -> CmdResult<()> {
    let root = state.root()?;
    if slot().lock().unwrap().is_some() {
        return Err("a simulation is already running".into());
    }
    let child = match engine.as_str() {
        "wokwi" => {
            let dir = root.join("sim").join("wokwi");
            std::fs::create_dir_all(&dir).map_err(e)?;
            let rel = |p: &str| -> CmdResult<String> {
                let abs = super::resolve(&root, p)?;
                if !abs.is_file() {
                    return Err(format!("{p} not found: build the firmware first"));
                }
                Ok(pathdiff(&abs, &dir))
            };
            let fw = rel(&firmware)?;
            let elf_rel = elf.as_deref().filter(|x| !x.is_empty()).map(rel).transpose()?;
            std::fs::write(dir.join("wokwi.toml"), mn_sim::wokwi::toml(&fw, elf_rel.as_deref())).map_err(e)?;
            if !dir.join("diagram.json").exists() {
                std::fs::write(dir.join("diagram.json"), mn_sim::wokwi::diagram(&board).map_err(e)?).map_err(e)?;
            }
            let token = std::env::var("WOKWI_CLI_TOKEN").ok().or_else(|| keychain::get("wokwi")).ok_or("Wokwi needs an API token (wokwi.com → CLI token); paste it in the simulator settings")?;
            let bin = std::env::var_os("MN_WOKWI_CLI").map(PathBuf::from).unwrap_or_else(|| "wokwi-cli".into());
            Command::new(&bin)
                .args(mn_sim::wokwi::args(&dir, timeout_s.clamp(1, 3600) * 1000, expect.as_deref()))
                .env("WOKWI_CLI_TOKEN", token)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|x| if x.kind() == std::io::ErrorKind::NotFound { "wokwi-cli is not installed (see docs.wokwi.com/wokwi-ci)".to_string() } else { x.to_string() })?
        }
        "renode" => {
            let p = mn_sim::renode::platform(&board).map_err(e)?;
            let elf_abs = super::resolve(&root, elf.as_deref().filter(|x| !x.is_empty()).unwrap_or(&firmware))?;
            if !elf_abs.is_file() {
                return Err("ELF not found: build the firmware first".into());
            }
            let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(e)?;
            let script = std::env::temp_dir().join(format!("mn-renode-{}.resc", std::process::id()));
            std::fs::write(&script, mn_sim::renode::script(p, &elf_abs, port).map_err(e)?).map_err(e)?;
            let bin = std::env::var_os("MN_RENODE").map(PathBuf::from).unwrap_or_else(|| "renode".into());
            let child = Command::new(&bin)
                .args(mn_sim::renode::args(&script))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|x| if x.kind() == std::io::ErrorKind::NotFound { "renode is not installed (renode.io)".to_string() } else { x.to_string() })?;
            // UART over TCP: connect once Renode has created the socket.
            let a2 = app.clone();
            std::thread::spawn(move || {
                let t0 = Instant::now();
                let mut stream = loop {
                    match std::net::TcpStream::connect(("127.0.0.1", port)) {
                        Ok(s) => break s,
                        Err(_) if t0.elapsed() < Duration::from_secs(60) && slot().lock().unwrap().is_some() => std::thread::sleep(Duration::from_millis(200)),
                        Err(x) => {
                            let _ = a2.emit("sim://line", json!({ "text": format!("(could not reach the simulated UART: {x})") }));
                            return;
                        }
                    }
                };
                let mut lines = mn_sim::Lines::default();
                let mut buf = [0u8; 4096];
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    for l in lines.push(&buf[..n]) {
                        emit_line(&a2, l);
                    }
                }
            });
            child
        }
        o => return Err(format!("unknown simulator {o}")),
    };
    let child = Arc::new(Mutex::new(Some(child)));
    // Wokwi prints the serial output on stdout; Renode's stdout is its monitor log.
    {
        let mut c = child.lock().unwrap();
        let ch = c.as_mut().expect("child");
        let out = ch.stdout.take();
        let err = ch.stderr.take();
        let is_wokwi = engine == "wokwi";
        let a2 = app.clone();
        std::thread::spawn(move || {
            let Some(mut out) = out else { return };
            let mut lines = mn_sim::Lines::default();
            let mut buf = [0u8; 4096];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for l in lines.push(&buf[..n]) {
                    if is_wokwi {
                        emit_line(&a2, l);
                    } else {
                        let _ = a2.emit("sim://log", json!({ "text": l }));
                    }
                }
            }
        });
        let a3 = app.clone();
        std::thread::spawn(move || {
            let Some(mut err) = err else { return };
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            for l in s.lines().filter(|l| !l.trim().is_empty()) {
                let _ = a3.emit("sim://log", json!({ "text": l }));
            }
        });
    }
    let taken = child.lock().unwrap().take().expect("child");
    *slot().lock().unwrap() = Some(Run { child: taken, engine: engine.clone(), started: Instant::now() });
    // Watch for exit (Wokwi's exit code is the test result).
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(200));
        let mut s = slot().lock().unwrap();
        let Some(r) = s.as_mut() else { return };
        if let Ok(Some(status)) = r.child.try_wait() {
            let _ = app.emit("sim://exit", json!({ "engine": r.engine, "code": status.code(), "seconds": r.started.elapsed().as_secs_f64() }));
            *s = None;
            return;
        }
    });
    Ok(())
}

#[tauri::command]
pub fn sim_stop() {
    if let Some(mut r) = slot().lock().unwrap().take() {
        let _ = r.child.kill();
        let _ = r.child.wait();
    }
}

#[tauri::command]
pub fn sim_running() -> bool {
    slot().lock().unwrap().is_some()
}

/// `target` relative to `base` (both absolute), with `/`.
fn pathdiff(target: &std::path::Path, base: &std::path::Path) -> String {
    let t: Vec<_> = target.components().collect();
    let b: Vec<_> = base.components().collect();
    let common = t.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out: Vec<String> = std::iter::repeat_n("..".to_string(), b.len() - common).collect();
    out.extend(t[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    out.join("/")
}
