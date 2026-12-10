//! Standalone `mn-engine` CLI binary (ADR 0024 §9, ADR 0025 §3).

use mn_engine::drive::VolumeTable;
use mn_engine::library;
use mn_engine::runplan::{LoadMode, RunOverrides};
use mn_engine::settings::EngineSettings;
use mn_engine::{
    agent, catalog, fit, hw::HardwareInfo, rpc, runtime, server, store, EngineDir, RpcStatus,
    RpcSupervisor, ServerStatus, ServerSupervisor, DEFAULT_RPC_HOST, DEFAULT_RPC_PORT,
    LLAMA_CPP_TAG,
};
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "\
mn-engine: Maker's Notebook built-in local model engine

USAGE:
  mn-engine [--engine-dir DIR] hw [--json]
  mn-engine [--engine-dir DIR] catalog [--json]
  mn-engine [--engine-dir DIR] list [--json]
  mn-engine [--engine-dir DIR] pull <catalog-id | owner/repo:file> [--vision]
  mn-engine [--engine-dir DIR] import [<model-id>] [--dry-run] [--vision]
  mn-engine [--engine-dir DIR] rm <model-id>
  mn-engine [--engine-dir DIR] runtime status|download|build
  mn-engine [--engine-dir DIR] serve <model-id> [--port N] [--ctx N] [--library ID] [--load-mode M]
  mn-engine [--engine-dir DIR] plan <model-id> [--library ID] [--load-mode mmap|no-mmap|mlock|dio] [--json]
  mn-engine [--engine-dir DIR] library list|add <path> [--name N] [--read-only]|scan <id>|bench <id> [--write]|rm <id>
  mn-engine [--engine-dir DIR] args <model-id> [--port N] [--ctx N]
  mn-engine [--engine-dir DIR] agent --listen 127.0.0.1:PORT --token-file PATH
  mn-engine [--engine-dir DIR] rpc [--host H] [--port P] [--cache]
  mn-engine gate                 (SSH forced command; reads SSH_ORIGINAL_COMMAND)
  mn-engine gate-admin check|stop-all
";

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_signal(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn install_signal_handlers() {
    // SAFETY: `handle_signal` only performs an atomic store, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGINT, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handle_signal as *const () as libc::sighandler_t);
    }
}

#[cfg(not(unix))]
fn install_signal_handlers() {}

fn format_gib(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

fn parse_global_engine_dir(raw_args: &[String]) -> Result<(EngineDir, Vec<String>), String> {
    let mut override_dir: Option<PathBuf> = None;
    let mut rest = Vec::with_capacity(raw_args.len());
    let mut i = 0;
    while i < raw_args.len() {
        let a = &raw_args[i];
        if a == "--engine-dir" {
            let val = raw_args
                .get(i + 1)
                .ok_or_else(|| "--engine-dir requires a path argument".to_string())?;
            override_dir = Some(PathBuf::from(val));
            i += 2;
        } else if let Some(val) = a.strip_prefix("--engine-dir=") {
            if val.is_empty() {
                return Err("--engine-dir requires a non-empty path".into());
            }
            override_dir = Some(PathBuf::from(val));
            i += 1;
        } else {
            rest.push(a.clone());
            i += 1;
        }
    }
    let dir = match override_dir {
        Some(p) => EngineDir::new(p),
        None => EngineDir::default_dir()?,
    };
    Ok((dir, rest))
}

struct ServeFlags {
    model_id: Option<String>,
    port: Option<u16>,
    ctx: Option<u32>,
}

fn parse_port_and_ctx(args: &[String]) -> Result<ServeFlags, String> {
    let mut model_id: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut ctx: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                let v = args.get(i + 1).ok_or("--port requires a number")?;
                port = Some(
                    v.parse::<u16>()
                        .map_err(|_| format!("invalid --port value {v:?}"))?,
                );
                i += 2;
            }
            "--ctx" => {
                let v = args.get(i + 1).ok_or("--ctx requires a number")?;
                ctx = Some(
                    v.parse::<u32>()
                        .map_err(|_| format!("invalid --ctx value {v:?}"))?,
                );
                i += 2;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown flag {other:?}"));
            }
            positional => {
                if model_id.is_some() {
                    return Err(format!("unexpected extra argument {positional:?}"));
                }
                model_id = Some(positional.to_string());
                i += 1;
            }
        }
    }
    Ok(ServeFlags { model_id, port, ctx })
}

fn cmd_hw(args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let hw = HardwareInfo::probe();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&hw).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    println!("{}", hw.summary_line());
    println!(
        "RAM:     {} total, {} available",
        format_gib(hw.ram_total_bytes),
        format_gib(hw.ram_available_bytes)
    );
    println!(
        "CPU:     {} physical cores, {} logical threads",
        hw.cpu_physical_cores, hw.cpu_logical_cores
    );
    println!(
        "Vulkan:  {}",
        if hw.vulkan_loader {
            "present"
        } else {
            "not found"
        }
    );
    if hw.gpus.is_empty() {
        println!("GPUs:    none detected");
    } else {
        for (i, g) in hw.gpus.iter().enumerate() {
            println!(
                "GPU #{i}:  {} ({:?}) — {} total, {} free",
                g.name,
                g.vendor,
                format_gib(g.vram_total_bytes),
                format_gib(g.vram_free_bytes)
            );
        }
    }
    Ok(())
}

fn cmd_catalog(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let hw = HardwareInfo::probe();
    let installed = store::load_index(dir).unwrap_or_default();
    let entries = catalog::catalog();

    if json {
        let rows: Vec<serde_json::Value> = entries
            .iter()
            .map(|e| {
                let est = fit::evaluate_catalog_entry(e, &hw);
                let is_installed = installed.iter().any(|m| m.id == e.id);
                serde_json::json!({
                    "entry": e,
                    "fit": est,
                    "installed": is_installed,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    println!(
        "{:<34} {:>9} {:>6} {:<6} {:<6} {:<8} {:<10}",
        "ID", "SIZE", "PARAMS", "MOE", "VISION", "FIT", "STATUS"
    );
    println!("{}", "-".repeat(86));
    for e in &entries {
        let est = fit::evaluate_catalog_entry(e, &hw);
        let is_installed = installed.iter().any(|m| m.id == e.id);
        let vision = if e.mmproj.is_some() { "yes" } else { "no" };
        let moe = if e.moe { "yes" } else { "no" };
        let status = if is_installed { "installed" } else { "-" };
        println!(
            "{:<34} {:>9} {:>5.0}B {:<6} {:<6} {:<8} {:<10}",
            e.id,
            format_gib(e.bytes),
            e.params_b,
            moe,
            vision,
            est.verdict.as_str(),
            status
        );
    }
    Ok(())
}

fn cmd_list(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let models = store::load_index(dir)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&models).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    if models.is_empty() {
        println!("No models installed in {}.", dir.models_dir().display());
        return Ok(());
    }
    let hw = HardwareInfo::probe();
    println!(
        "{:<34} {:>10} {:<8} {:<8} PATH",
        "ID", "SIZE", "SOURCE", "FIT"
    );
    println!("{}", "-".repeat(80));
    for m in &models {
        let cat_ctx = catalog::find_by_id(&m.id).map(|c| c.ctx);
        let meta = mn_engine::gguf::read_metadata(&dir.model_path(&m.path)).ok();
        let est = fit::evaluate_fit(m.bytes, cat_ctx, meta.as_ref(), &hw);
        println!(
            "{:<34} {:>10} {:<8} {:<8} {}",
            m.id,
            format_gib(m.bytes),
            m.source.as_str(),
            est.verdict.as_str(),
            m.path
        );
    }
    Ok(())
}

fn cmd_pull(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let vision = args.iter().any(|a| a == "--vision");
    let spec = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .ok_or("usage: mn-engine pull <catalog-id | owner/repo:file> [--vision]")?;
    install_signal_handlers();
    let entry = store::pull_model(
        dir,
        spec,
        store::HF_BASE_URL,
        vision,
        &STOP_REQUESTED,
        &|done, total| {
            let pct = if total > 0 {
                (done as f64 / total as f64) * 100.0
            } else {
                0.0
            };
            eprint!(
                "\rdownloading {spec}: {} / {} ({pct:.1}%)   ",
                format_gib(done),
                format_gib(total)
            );
            let _ = std::io::stderr().flush();
        },
    )?;
    eprintln!();
    println!(
        "installed {} ({}) -> {}",
        entry.id,
        format_gib(entry.bytes),
        dir.model_path(&entry.path).display()
    );
    Ok(())
}

fn cmd_import(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let vision = args.iter().any(|a| a == "--vision");
    let only = args.iter().find(|a| !a.starts_with("--"));
    let roots = store::ScanRoots::from_env();
    let candidates: Vec<_> = store::scan_imports(&roots)
        .into_iter()
        .filter(|c| only.is_none_or(|id| &c.id == id))
        .collect();
    if candidates.is_empty() {
        println!("No importable models found in LM Studio, Hugging Face or llama.cpp caches.");
        return Ok(());
    }
    for cand in &candidates {
        let mm = cand
            .mmproj_path
            .as_ref()
            .filter(|_| vision || dry_run)
            .and_then(|p| p.file_name())
            .map(|n| format!(" (+ {})", n.to_string_lossy()))
            .unwrap_or_default();
        if dry_run {
            println!(
                "[dry-run] {} ({}, {}): {}{}",
                cand.id,
                cand.origin,
                format_gib(cand.bytes),
                cand.path.display(),
                mm
            );
        } else {
            let entry = store::import_candidate(dir, cand, vision)?;
            println!(
                "imported {} ({}) -> {}{}",
                entry.id,
                format_gib(entry.bytes),
                dir.model_path(&entry.path).display(),
                mm
            );
        }
    }
    Ok(())
}

fn cmd_rm(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let id = args.first().ok_or("usage: mn-engine rm <model-id>")?;
    let removed = store::delete_model(dir, id)?;
    println!("removed {} ({})", removed.id, removed.path);
    Ok(())
}

fn cmd_runtime(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let settings = EngineSettings::load(dir)?;
    let hw = HardwareInfo::probe();
    match sub {
        "status" => {
            let dl_backend = runtime::select_download_backend(&hw, settings.runtime);
            let (build_backend, build_flag) = runtime::detect_build_backend();
            match runtime::locate_runtime(dir, &settings) {
                Some(loc) => {
                    println!("status:           installed ({})", loc.source.as_str());
                    println!("binary:           {}", loc.binary.display());
                    if let Some(tag) = &loc.tag {
                        println!("tag:              {tag}");
                    }
                    if let Some(b) = &loc.backend {
                        println!("backend:          {b}");
                    }
                }
                None => {
                    println!(
                        "status:           not installed (pinned tag {LLAMA_CPP_TAG})"
                    );
                }
            }
            println!("preference:       {}", settings.runtime.as_str());
            println!("download backend: {dl_backend}");
            println!(
                "build backend:    {}{}",
                build_backend,
                build_flag.map(|f| format!(" ({f})")).unwrap_or_default()
            );
            Ok(())
        }
        "download" => {
            let loc = runtime::download_runtime(dir, &hw, settings.runtime, &|line| {
                println!("{line}");
            })?;
            println!("runtime ready at {}", loc.binary.display());
            Ok(())
        }
        "build" => {
            let loc = runtime::build_runtime_from_source(dir, &hw, &|line| {
                println!("{line}");
            })?;
            println!("runtime built at {}", loc.binary.display());
            Ok(())
        }
        other => Err(format!(
            "unknown runtime subcommand {other:?} (expected status, download, or build)"
        )),
    }
}

fn cmd_args(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let ServeFlags {
        model_id: Some(model_id),
        port,
        ctx,
    } = parse_port_and_ctx(args)?
    else {
        return Err("usage: mn-engine args <model-id> [--port N] [--ctx N]".into());
    };
    let (bin, cmd_args) = server::command_line_for_model(dir, &model_id, port, ctx)?;
    let mut parts = Vec::with_capacity(1 + cmd_args.len());
    parts.push(shell_quote(&bin.to_string_lossy()));
    for a in &cmd_args {
        parts.push(shell_quote(a));
    }
    println!("{}", parts.join(" "));
    Ok(())
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '=')
        })
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Remaining args, `--library ID`, `--load-mode M`.
type LibraryFlags = (Vec<String>, Option<String>, Option<LoadMode>);

/// Remove `--library ID` and `--load-mode M` from `args`.
fn take_library_flags(args: &[String]) -> Result<LibraryFlags, String> {
    let mut rest = Vec::new();
    let mut library = None;
    let mut load_mode = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--library" => {
                library = Some(args.get(i + 1).ok_or("--library requires an id")?.clone());
                i += 2;
            }
            "--load-mode" => {
                let v = args.get(i + 1).ok_or("--load-mode requires a value")?;
                load_mode = Some(match v.as_str() {
                    "mmap" => LoadMode::Mmap,
                    "no-mmap" | "none" => LoadMode::NoMmap,
                    "mlock" => LoadMode::Mlock,
                    "dio" => LoadMode::DirectIo,
                    other => return Err(format!("invalid --load-mode {other:?} (mmap, no-mmap, mlock, dio)")),
                });
                i += 2;
            }
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }
    Ok((rest, library, load_mode))
}

fn cmd_plan(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let args: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    let (rest, lib, load_mode) = take_library_flags(&args)?;
    let id = rest.first().ok_or("usage: mn-engine plan <model-id> [--library ID]")?;
    let model = library::resolve_model(dir, &VolumeTable::snapshot(), id, lib.as_deref())?;
    let ov = load_mode.map(|m| RunOverrides { load_mode: Some(m), ..Default::default() });
    let (plan, _) = server::plan_for_model(dir, &model, ov.as_ref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?);
        return Ok(());
    }
    println!("model:     {} ({})", model.entry.id, model.abs_path.display());
    println!("library:   {} [{}]", model.library_name, model.on_drive.kind.label());
    println!("load mode: {}", plan.load_mode_reason);
    println!("gpu:       {}", plan.gpu_layers_reason);
    println!("moe:       {}", plan.moe_reason);
    println!("flags:     {}", if plan.args.is_empty() { "(runtime defaults)".to_string() } else { plan.args.join(" ") });
    for s in &plan.skipped {
        println!("skipped:   {s}");
    }
    for w in &plan.warnings {
        println!("warning:   {w}");
    }
    println!("{}", plan.explanation);
    Ok(())
}

fn cmd_library(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let table = VolumeTable::snapshot();
    match args.first().map(String::as_str).unwrap_or("list") {
        "list" => {
            for v in library::library_views(dir, &table)? {
                let b = v.library.bench.as_ref().map(|b| {
                    format!(" seq {:.0} MB/s, rand256K {:.0} MB/s, 4K {:.0} IOPS ({})", b.seq_read_mbps, b.rand_read_mbps, b.rand_4k_iops, b.method)
                });
                println!(
                    "{:<16} {:<8} {:<8} {}{}{} free {} models {}{}{}",
                    v.library.id,
                    v.library.drive.label(),
                    if v.online { "online" } else { "offline" },
                    v.resolved_path.as_ref().unwrap_or(&v.library.path).display(),
                    if v.effective_read_only { " [ro]" } else { "" },
                    if v.library.preferred_for_new { " [default]" } else { "" },
                    format_gib(v.free_bytes),
                    v.model_count,
                    b.unwrap_or_default(),
                    v.note.map(|n| format!(" ({n})")).unwrap_or_default(),
                );
            }
            Ok(())
        }
        "add" => {
            let path = args.get(1).ok_or("usage: mn-engine library add <path> [--name N] [--read-only]")?;
            let name = args.iter().position(|a| a == "--name").and_then(|i| args.get(i + 1));
            let ro = args.iter().any(|a| a == "--read-only");
            let lib = library::add_library(dir, &table, std::path::Path::new(path), name.map(String::as_str), ro)?;
            println!("added {} ({}, {:?}) at {}", lib.id, lib.drive.label(), lib.kind, lib.path.display());
            let rep = library::scan_library(dir, &table, &lib.id)?;
            println!("indexed {} model(s) in place", rep.added);
            Ok(())
        }
        "scan" => {
            let id = args.get(1).ok_or("usage: mn-engine library scan <id>")?;
            let rep = library::scan_library(dir, &table, id)?;
            println!("added {}, updated {}, unchanged {}, removed {}", rep.added, rep.updated, rep.unchanged, rep.removed);
            for s in rep.skipped {
                println!("skipped: {s}");
            }
            Ok(())
        }
        "bench" => {
            let id = args.get(1).ok_or("usage: mn-engine library bench <id> [--write]")?;
            let write = args.iter().any(|a| a == "--write");
            let cancel = AtomicBool::new(false);
            let r = library::bench_library(dir, &table, id, write, &cancel, &|_, _, _| {})?;
            println!(
                "sequential {:.0} MB/s, random 256K {:.0} MB/s, random 4K {:.0} IOPS, method {}, read {} in {} ms ({}){}",
                r.seq_read_mbps,
                r.rand_read_mbps,
                r.rand_4k_iops,
                r.method,
                format_gib(r.bytes_read),
                r.elapsed_ms,
                r.file,
                r.write_mbps.map(|w| format!(", write {w:.0} MB/s")).unwrap_or_default()
            );
            Ok(())
        }
        "rm" => {
            let id = args.get(1).ok_or("usage: mn-engine library rm <id>")?;
            let l = library::remove_library(dir, id)?;
            println!("removed library {} ({}); files untouched", l.id, l.path.display());
            Ok(())
        }
        other => Err(format!("unknown library subcommand {other:?}")),
    }
}

fn cmd_serve(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let (args, library, load_mode) = take_library_flags(args)?;
    let ServeFlags {
        model_id: Some(model_id),
        port,
        ctx,
    } = parse_port_and_ctx(&args)?
    else {
        return Err("usage: mn-engine serve <model-id> [--port N] [--ctx N] [--library ID] [--load-mode M]".into());
    };
    install_signal_handlers();
    let supervisor = ServerSupervisor::new();
    let req = server::StartRequest {
        library,
        port,
        ctx,
        overrides: load_mode.map(|m| RunOverrides { load_mode: Some(m), ..Default::default() }),
        ..server::StartRequest::new(model_id)
    };
    let started = std::time::Instant::now();
    let status = supervisor.start_request(dir, &req)?;
    if let Some(plan) = supervisor.last_plan() {
        println!("plan:     {} | flags: {}", plan.load_mode_reason, plan.args.join(" "));
    }
    println!("ready_ms: {}", started.elapsed().as_millis());
    if let ServerStatus::Running {
        model,
        port,
        base_url,
    } = status
    {
        println!("model:    {model}");
        println!("port:     {port}");
        println!("base_url: {base_url}");
        println!("api_key:  {}", dir.api_key_file().display());
    }
    while !STOP_REQUESTED.load(Ordering::SeqCst) && supervisor.is_alive() {
        std::thread::sleep(Duration::from_millis(100));
    }
    supervisor.stop();
    Ok(())
}

fn parse_agent_flags(args: &[String]) -> Result<(SocketAddr, PathBuf), String> {
    let mut listen: Option<SocketAddr> = None;
    let mut token_file: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--listen" {
            let v = args.get(i + 1).ok_or("--listen requires an address (e.g. 127.0.0.1:39290)")?;
            listen = Some(
                v.parse::<SocketAddr>()
                    .map_err(|e| format!("invalid --listen address {v:?}: {e}"))?,
            );
            i += 2;
        } else if let Some(v) = a.strip_prefix("--listen=") {
            listen = Some(
                v.parse::<SocketAddr>()
                    .map_err(|e| format!("invalid --listen address {v:?}: {e}"))?,
            );
            i += 1;
        } else if a == "--token-file" {
            let v = args.get(i + 1).ok_or("--token-file requires a path")?;
            token_file = Some(PathBuf::from(v));
            i += 2;
        } else if let Some(v) = a.strip_prefix("--token-file=") {
            if v.is_empty() {
                return Err("--token-file requires a non-empty path".into());
            }
            token_file = Some(PathBuf::from(v));
            i += 1;
        } else {
            return Err(format!("unknown agent argument {a:?}"));
        }
    }
    let listen = listen.ok_or(
        "usage: mn-engine agent --listen 127.0.0.1:PORT --token-file PATH (missing --listen)",
    )?;
    let token_file = token_file.ok_or(
        "usage: mn-engine agent --listen 127.0.0.1:PORT --token-file PATH (missing --token-file)",
    )?;
    Ok((listen, token_file))
}

fn cmd_agent(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let (listen, token_file) = parse_agent_flags(args)?;
    let token = agent::read_token_file(&token_file)?;
    install_signal_handlers();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_sig = stop.clone();
    std::thread::spawn(move || {
        while !stop_for_sig.load(Ordering::SeqCst) {
            if STOP_REQUESTED.load(Ordering::SeqCst) {
                stop_for_sig.store(true, Ordering::SeqCst);
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });

    println!("agent listening on {listen}");
    let res = agent::serve(dir.clone(), listen, token, stop.clone());
    stop.store(true, Ordering::SeqCst);
    res
}

fn parse_rpc_flags(args: &[String]) -> Result<(String, u16, bool), String> {
    let mut host = DEFAULT_RPC_HOST.to_string();
    let mut port = DEFAULT_RPC_PORT;
    let mut cache = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--host" | "-H" => {
                let v = args.get(i + 1).ok_or("--host requires an address")?;
                if v.trim().is_empty() {
                    return Err("--host must not be empty".into());
                }
                host = v.trim().to_string();
                i += 2;
            }
            "--port" | "-p" => {
                let v = args.get(i + 1).ok_or("--port requires a number")?;
                port = v
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --port value {v:?}"))?;
                i += 2;
            }
            "--cache" | "-c" => {
                cache = true;
                i += 1;
            }
            other if other.starts_with("--host=") => {
                let v = other.trim_start_matches("--host=").trim();
                if v.is_empty() {
                    return Err("--host must not be empty".into());
                }
                host = v.to_string();
                i += 1;
            }
            other if other.starts_with("--port=") => {
                let v = other.trim_start_matches("--port=").trim();
                port = v
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --port value {v:?}"))?;
                i += 1;
            }
            other => {
                return Err(format!(
                    "unknown rpc flag {other:?} (usage: mn-engine rpc [--host H] [--port P] [--cache])"
                ));
            }
        }
    }
    Ok((host, port, cache))
}

fn cmd_rpc(dir: &EngineDir, args: &[String]) -> Result<(), String> {
    let (host, port, cache) = parse_rpc_flags(args)?;
    let _ = rpc::DEFAULT_RPC_PORT;
    install_signal_handlers();
    let sup = RpcSupervisor::new();
    let status = sup.start(dir, &host, port, cache)?;
    if let RpcStatus::Running { host, port, cache } = status {
        println!("rpc host:  {host}");
        println!("rpc port:  {port}");
        println!("rpc cache: {cache}");
    }
    while !STOP_REQUESTED.load(Ordering::SeqCst) && sup.is_alive() {
        std::thread::sleep(Duration::from_millis(100));
    }
    sup.stop();
    Ok(())
}

/// Gate verbs take no `--engine-dir`: every path comes from where this binary is installed.
#[cfg(target_os = "linux")]
fn run_gate_verb(raw_args: &[String]) -> Option<i32> {
    let rest = raw_args.get(1..).unwrap_or_default();
    match raw_args.first().map(String::as_str) {
        Some("gate") => Some(mn_engine::gate::run_gate(rest)),
        Some("gate-worker") => Some(mn_engine::gate::run_worker(rest)),
        Some("gate-admin") => Some(mn_engine::gate::run_admin(rest)),
        _ => None,
    }
}

#[cfg(not(target_os = "linux"))]
fn run_gate_verb(raw_args: &[String]) -> Option<i32> {
    match raw_args.first().map(String::as_str) {
        Some("gate" | "gate-worker" | "gate-admin") => {
            eprintln!("mn-gate: error: the spawn gate is only available on Linux");
            Some(1)
        }
        _ => None,
    }
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = run_gate_verb(&raw_args) {
        std::process::exit(code);
    }
    let (dir, args) = parse_global_engine_dir(&raw_args)?;
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(USAGE.into());
    };
    let rest = &args[1..];
    match cmd {
        "hw" => cmd_hw(rest),
        "catalog" => cmd_catalog(&dir, rest),
        "list" => cmd_list(&dir, rest),
        "pull" => cmd_pull(&dir, rest),
        "import" => cmd_import(&dir, rest),
        "rm" => cmd_rm(&dir, rest),
        "runtime" => cmd_runtime(&dir, rest),
        "args" => cmd_args(&dir, rest),
        "serve" => cmd_serve(&dir, rest),
        "plan" => cmd_plan(&dir, rest),
        "library" => cmd_library(&dir, rest),
        "agent" => cmd_agent(&dir, rest),
        "rpc" => cmd_rpc(&dir, rest),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
