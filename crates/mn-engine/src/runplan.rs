//! Run-time options for drive-resident models (ADR 0024, "Model libraries on
//! other drives").
//!
//! [`choose_plan`] picks the load mode (mmap / no-mmap / mmap+mlock / direct
//! I/O), GPU layers and MoE expert placement from hardware, model size and the
//! drive the model lives on, applies user overrides, and only emits flags that
//! the installed `llama-server` lists in its `--help` ([`HelpCaps`]). Builds
//! differ: b12503 replaced `--mmap/--no-mmap/--mlock` with
//! `--load-mode {auto,none,mmap,mlock,mmap+mlock,dio}`, so each logical choice
//! has an ordered list of spellings and unknown ones are reported as skipped.

use crate::bench::BenchResult;
use crate::drive::DriveKind;
use crate::fit::{OVERHEAD_BYTES, VRAM_SAFETY_MARGIN_BYTES};
use crate::EngineDir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

const GB: f64 = 1_000_000_000.0;
/// RAM kept free for the OS and the app when deciding what fits (1 GiB).
pub const RAM_HEADROOM_BYTES: u64 = 1024 * 1024 * 1024;
/// Share of a MoE GGUF taken by expert tensors (heuristic for offload sizing).
pub const MOE_EXPERT_SHARE: f64 = 0.9;

/// Flags and load-mode values the installed `llama-server` accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpCaps {
    pub flags: BTreeSet<String>,
    /// Values listed under `--load-mode` (e.g. `mmap`, `none`, `mmap+mlock`, `dio`).
    pub load_modes: BTreeSet<String>,
}

impl HelpCaps {
    /// True when `flag` (e.g. `--n-cpu-moe`, `-ot`) appears in the help text.
    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }

    /// True when no help text could be read (nothing optional is emitted then).
    pub fn is_empty(&self) -> bool {
        self.flags.is_empty()
    }
}

/// Parse `llama-server --help`: option names come from lines that start with
/// `-`, up to the two-space gap before the description.
pub fn parse_help(text: &str) -> HelpCaps {
    let mut caps = HelpCaps::default();
    let mut in_load_mode = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if line.starts_with('-') && !line.starts_with("-----") {
            // `-ngl,  --gpu-layers, --n-gpu-layers N   description`: flags until
            // the first non-flag token that does not end with a comma.
            in_load_mode = false;
            for tok in line.split_whitespace() {
                let name = tok.trim_end_matches(',');
                if name.starts_with('-') && name.len() > 1 {
                    if name == "--load-mode" {
                        in_load_mode = true;
                    }
                    caps.flags.insert(name.to_string());
                } else if !tok.ends_with(',') {
                    break;
                }
            }
            continue;
        }
        if in_load_mode {
            if let Some(rest) = trimmed.strip_prefix("- ") {
                if let Some((val, _)) = rest.split_once(':') {
                    let v = val.trim();
                    if !v.is_empty() && !v.contains(' ') {
                        caps.load_modes.insert(v.to_string());
                    }
                }
            }
        }
    }
    caps
}

/// How model weights are read from the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadMode {
    /// Memory-map the file: pages stream from the drive on demand; low RAM use.
    Mmap,
    /// Read the whole file into memory first (better for HDD and network).
    NoMmap,
    /// mmap and lock the pages in RAM (never paged out).
    Mlock,
    /// Direct I/O read, bypassing the page cache.
    DirectIo,
}

impl LoadMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mmap => "mmap",
            Self::NoMmap => "no-mmap",
            Self::Mlock => "mmap + mlock",
            Self::DirectIo => "direct I/O",
        }
    }
}

/// User overrides for one model (persisted in `settings.json` → `run_overrides`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_mode: Option<LoadMode>,
    /// `"auto"`, `"all"` or a layer count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_layers: Option<String>,
    /// MoE: keep the experts of the first N layers off the GPU (`0` = all on GPU).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_cpu_moe: Option<u32>,
    /// MoE: keep all experts off the GPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_moe: Option<bool>,
}

impl RunOverrides {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Where the weights end up while running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Residency {
    Vram,
    VramAndRam,
    Ram,
    /// Larger than free RAM + VRAM: pages are re-read from the drive.
    StreamFromDrive,
}

/// Everything [`choose_plan`] needs.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanInputs {
    pub model_bytes: u64,
    pub kv_bytes: u64,
    pub is_moe: bool,
    pub block_count: Option<u32>,
    pub expert_count: u32,
    pub expert_used_count: u32,
    pub drive: DriveKind,
    pub rotational: bool,
    pub bench: Option<BenchResult>,
    pub ram_available: u64,
    pub vram_free: u64,
    pub has_gpu: bool,
    /// `RLIMIT_MEMLOCK` in bytes; `None` = unlimited.
    pub memlock_limit: Option<u64>,
}

/// The chosen run-time options, the flags for them, and a plain explanation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunPlan {
    pub load_mode: LoadMode,
    pub load_mode_reason: String,
    pub load_mode_overridden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_layers: Option<String>,
    pub gpu_layers_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_cpu_moe: Option<u32>,
    pub cpu_moe_all: bool,
    pub moe_reason: String,
    /// The plan decided MoE expert placement (base `--n-cpu-moe` is replaced).
    pub moe_managed: bool,
    pub residency: Residency,
    pub streaming: bool,
    /// Flags that will be passed (all verified present in `--help`).
    pub args: Vec<String>,
    /// Choices that could not be expressed with this runtime's flags.
    pub skipped: Vec<String>,
    pub explanation: String,
    pub read_mbps: f64,
    pub rand_read_mbps: f64,
    /// `"benchmark"` or `"typical"`.
    pub speed_source: String,
    pub est_load_secs: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_first_token_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_tok_s: Option<f64>,
    pub warnings: Vec<String>,
}

/// Typical `(sequential, random 256 KiB)` read MB/s for a drive class.
pub fn typical_read_mbps(kind: DriveKind, rotational: bool) -> (f64, f64) {
    match kind {
        DriveKind::Nvme => (2000.0, 800.0),
        DriveKind::Ssd => (450.0, 250.0),
        DriveKind::Usb if rotational => (120.0, 15.0),
        DriveKind::Usb => (350.0, 120.0),
        DriveKind::Hdd => (150.0, 20.0),
        DriveKind::Network => (100.0, 40.0),
        DriveKind::Ram => (5000.0, 3000.0),
        DriveKind::Unknown if rotational => (150.0, 20.0),
        DriveKind::Unknown => (300.0, 100.0),
    }
}

/// True for drives where one sequential read beats random page faults.
pub fn is_slow_random(kind: DriveKind, rotational: bool) -> bool {
    matches!(kind, DriveKind::Hdd | DriveKind::Network) || rotational
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GB)
}

fn drive_phrase(kind: DriveKind, rotational: bool) -> String {
    match kind {
        DriveKind::Nvme => "the NVMe drive".into(),
        DriveKind::Ssd => "the SSD".into(),
        DriveKind::Hdd => "the hard disk".into(),
        DriveKind::Usb if rotational => "the USB hard disk".into(),
        DriveKind::Usb => "the USB drive".into(),
        DriveKind::Network => "the network share".into(),
        DriveKind::Ram => "RAM".into(),
        DriveKind::Unknown => "the drive".into(),
    }
}

/// Regex for `-ot` that keeps the experts of layers `0..n` on the CPU.
pub fn expert_layers_pattern(n: u32) -> String {
    let layers: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    format!("blk\\.({})\\.ffn_(up|down|gate)_exps\\.=CPU", layers.join("|"))
}

/// `-ot` pattern that keeps every expert tensor on the CPU.
pub const ALL_EXPERTS_PATTERN: &str = "\\.ffn_(up|down|gate)_exps\\.=CPU";

/// Pick run-time options and their flags. Pure: same inputs, same plan.
pub fn choose_plan(inp: &PlanInputs, ov: &RunOverrides, caps: &HelpCaps) -> RunPlan {
    let usable_vram = if inp.has_gpu { inp.vram_free.saturating_sub(VRAM_SAFETY_MARGIN_BYTES) } else { 0 };
    let ram_budget = inp.ram_available.saturating_sub(RAM_HEADROOM_BYTES);
    let need = inp.model_bytes.saturating_add(inp.kv_bytes).saturating_add(OVERHEAD_BYTES);
    let residency = if inp.has_gpu && need <= usable_vram {
        Residency::Vram
    } else if need <= usable_vram.saturating_add(ram_budget) {
        if inp.has_gpu && usable_vram > 0 { Residency::VramAndRam } else { Residency::Ram }
    } else {
        Residency::StreamFromDrive
    };
    let streaming = residency == Residency::StreamFromDrive;
    let slow = is_slow_random(inp.drive, inp.rotational);
    let where_ = drive_phrase(inp.drive, inp.rotational);
    let mut warnings = Vec::new();

    // ---- load mode
    let ram_part = match residency {
        Residency::Vram => 0,
        _ => need.saturating_sub(usable_vram),
    };
    let memlock_ok = inp.memlock_limit.is_none_or(|l| l >= inp.model_bytes);
    let (auto_mode, auto_reason) = if streaming {
        if slow {
            warnings.push(format!(
                "Streaming a model from {where_} is very slow (random reads); copy it to an SSD library for usable speed."
            ));
        }
        (LoadMode::Mmap, format!("mmap: the model is larger than free memory, so pages stream from {where_} as needed"))
    } else if slow {
        (LoadMode::NoMmap, format!("no-mmap: one sequential read from {where_} is faster than random page faults"))
    } else if residency != Residency::Vram && ram_part > 0 && ram_part.saturating_mul(2) <= inp.ram_available && memlock_ok {
        (LoadMode::Mlock, "mmap + mlock: RAM comfortably fits the model, so its pages are locked and never re-read from the drive".to_string())
    } else {
        (LoadMode::Mmap, "mmap (default): the file is mapped and read once; RAM use stays low".to_string())
    };
    let (load_mode, load_mode_reason, load_mode_overridden) = match ov.load_mode {
        Some(m) if m != auto_mode => {
            if m == LoadMode::NoMmap && streaming {
                warnings.push("no-mmap needs the whole model in RAM, which does not fit; loading will likely fail or swap.".into());
            }
            if m == LoadMode::Mlock && !memlock_ok {
                warnings.push("mlock is limited by RLIMIT_MEMLOCK (ulimit -l); llama.cpp will warn and continue unlocked.".into());
            }
            (m, format!("{} (your setting; suggested: {})", m.label(), auto_mode.label()), true)
        }
        _ => (auto_mode, auto_reason, false),
    };

    let mut args: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let lm = |v: &str| caps.has("--load-mode") && caps.load_modes.contains(v);
    match load_mode {
        // The runtime default (`auto` = mmap, or mmap on older builds): no flag.
        LoadMode::Mmap => {}
        LoadMode::NoMmap => {
            if lm("none") {
                args.extend(["--load-mode".into(), "none".into()]);
            } else if caps.has("--no-mmap") {
                args.push("--no-mmap".into());
            } else {
                skipped.push("no-mmap (runtime has neither --load-mode none nor --no-mmap)".into());
            }
        }
        LoadMode::Mlock => {
            if lm("mmap+mlock") {
                args.extend(["--load-mode".into(), "mmap+mlock".into()]);
            } else if caps.has("--mlock") {
                args.push("--mlock".into());
            } else {
                skipped.push("mlock (runtime has neither --load-mode mmap+mlock nor --mlock)".into());
            }
        }
        LoadMode::DirectIo => {
            if lm("dio") {
                args.extend(["--load-mode".into(), "dio".into()]);
            } else if caps.has("--direct-io") {
                args.push("--direct-io".into());
            } else {
                skipped.push("direct I/O (runtime has neither --load-mode dio nor --direct-io)".into());
            }
        }
    }

    // ---- GPU layers
    let blocks = inp.block_count.unwrap_or(0);
    let has_fit = caps.has("--fit") || caps.has("-fit");
    let ngl_flag = ["-ngl", "--n-gpu-layers", "--gpu-layers"].into_iter().find(|f| caps.has(f));
    let (gpu_layers, gpu_layers_reason) = if let Some(v) = ov.gpu_layers.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        (Some(v.clone()), format!("{v} (your setting)"))
    } else if !inp.has_gpu {
        (None, "no usable GPU: runs on the CPU".to_string())
    } else if has_fit {
        (None, "auto: the runtime's --fit sizes GPU layers to free VRAM".to_string())
    } else if residency == Residency::Vram {
        (Some("all".into()), "all layers fit in VRAM".to_string())
    } else if blocks > 0 && !inp.is_moe {
        let n = ((blocks as f64) * usable_vram as f64 / need.max(1) as f64).floor() as u32;
        (Some(n.min(blocks).to_string()), format!("{n} of {blocks} layers fit in free VRAM"))
    } else {
        (None, "auto".to_string())
    };
    if let Some(v) = &gpu_layers {
        match ngl_flag {
            Some(f) => args.extend([f.to_string(), v.clone()]),
            None => skipped.push(format!("GPU layers {v} (runtime has no -ngl)")),
        }
    }

    // ---- MoE expert placement
    let mut n_cpu_moe = None;
    let mut cpu_moe_all = false;
    let moe_reason;
    if inp.is_moe && blocks > 0 {
        let auto_n = if inp.has_gpu && need > usable_vram {
            let overflow = (need - usable_vram) as f64;
            let expert_bytes = inp.model_bytes as f64 * MOE_EXPERT_SHARE;
            let n = ((blocks as f64) * overflow / expert_bytes.max(1.0) * 1.15).ceil() as u32;
            Some(n.clamp(1, blocks))
        } else if !inp.has_gpu {
            None
        } else {
            Some(0)
        };
        let chosen = if ov.cpu_moe == Some(true) {
            Some(blocks)
        } else {
            ov.n_cpu_moe.map(|n| n.min(blocks)).or(auto_n)
        };
        let overridden = ov.cpu_moe == Some(true) || ov.n_cpu_moe.is_some();
        match chosen {
            Some(0) | None => {
                moe_reason = if !inp.has_gpu {
                    "CPU only: all experts run from RAM / the drive".to_string()
                } else {
                    "all experts fit on the GPU".to_string()
                };
            }
            Some(n) if n >= blocks => {
                cpu_moe_all = true;
                n_cpu_moe = Some(blocks);
                moe_reason = format!(
                    "all experts stay in RAM / on {where_}; attention and shared weights run on the GPU{}",
                    if overridden { " (your setting)" } else { "" }
                );
                if caps.has("--cpu-moe") {
                    args.push("--cpu-moe".into());
                } else if caps.has("--n-cpu-moe") {
                    args.extend(["--n-cpu-moe".into(), blocks.to_string()]);
                } else if caps.has("-ot") || caps.has("--override-tensor") {
                    args.extend(["-ot".into(), ALL_EXPERTS_PATTERN.into()]);
                } else {
                    skipped.push("expert offload (runtime has no --cpu-moe/--n-cpu-moe/-ot)".into());
                }
            }
            Some(n) => {
                n_cpu_moe = Some(n);
                moe_reason = format!(
                    "experts of the first {n} of {blocks} layers stay in RAM / on {where_}; the rest and attention run on the GPU{}",
                    if overridden { " (your setting)" } else { "" }
                );
                if caps.has("--n-cpu-moe") {
                    args.extend(["--n-cpu-moe".into(), n.to_string()]);
                } else if caps.has("-ot") || caps.has("--override-tensor") {
                    args.extend(["-ot".into(), expert_layers_pattern(n)]);
                } else {
                    skipped.push(format!("expert offload for {n} layers (runtime has no --n-cpu-moe/-ot)"));
                }
            }
        }
    } else {
        moe_reason = "dense model".to_string();
    }

    // ---- estimates
    let (typ_seq, typ_rand) = typical_read_mbps(inp.drive, inp.rotational);
    let (read_mbps, rand_read_mbps, speed_source) = match &inp.bench {
        Some(b) if b.seq_read_mbps > 0.0 => (
            b.seq_read_mbps,
            if b.rand_read_mbps > 0.0 { b.rand_read_mbps } else { typ_rand },
            "benchmark".to_string(),
        ),
        _ => (typ_seq, typ_rand, "typical".to_string()),
    };
    let resident_cap = ram_budget.saturating_sub(inp.kv_bytes + OVERHEAD_BYTES).saturating_add(usable_vram);
    let loaded_bytes = if streaming { resident_cap.min(inp.model_bytes) } else { inp.model_bytes };
    let est_load_secs = loaded_bytes as f64 / (read_mbps * 1e6);
    let (est_tok_s, est_first_token_secs) = if streaming {
        let active_frac = if inp.is_moe && inp.expert_count > 0 {
            let used = if inp.expert_used_count > 0 { inp.expert_used_count } else { inp.expert_count.min(8) };
            (1.0 - MOE_EXPERT_SHARE) + MOE_EXPERT_SHARE * used as f64 / inp.expert_count as f64
        } else {
            1.0
        };
        let miss = (inp.model_bytes.saturating_sub(resident_cap)) as f64 / inp.model_bytes.max(1) as f64;
        let per_token = inp.model_bytes as f64 * active_frac * miss;
        let tps = if per_token > 0.0 { rand_read_mbps * 1e6 / per_token } else { 0.0 };
        let first = est_load_secs + if tps > 0.0 { 1.0 / tps } else { 0.0 };
        (Some(tps), Some(first))
    } else {
        (None, None)
    };

    // ---- explanation
    let size = gb(inp.model_bytes);
    let speed_note = if speed_source == "benchmark" {
        format!("based on your benchmark of {read_mbps:.0} MB/s")
    } else {
        format!("assuming a typical {read_mbps:.0} MB/s; run the drive benchmark for a better estimate")
    };
    let explanation = match residency {
        Residency::StreamFromDrive => {
            let mem = if inp.has_gpu {
                format!("your {} free RAM + {} free VRAM", gb(inp.ram_available), gb(usable_vram))
            } else {
                format!("your {} free RAM", gb(inp.ram_available))
            };
            format!(
                "This {size} model is larger than {mem}. It will stream from {where_}: loading takes about {:.0} s and the first token is slower, then about {:.1} tok/s (limited by the drive; {speed_note}).",
                est_load_secs.max(1.0),
                est_tok_s.unwrap_or(0.0)
            )
        }
        Residency::Vram => format!(
            "This {size} model fits in free VRAM ({}). Loading from {where_} takes about {:.0} s ({speed_note}); after that the drive is not used.",
            gb(usable_vram),
            est_load_secs.max(1.0)
        ),
        Residency::VramAndRam => format!(
            "This {size} model is split between VRAM ({} free) and RAM ({} free). Loading from {where_} takes about {:.0} s ({speed_note}); then it runs from memory.",
            gb(usable_vram),
            gb(inp.ram_available),
            est_load_secs.max(1.0)
        ),
        Residency::Ram => format!(
            "This {size} model fits in free RAM ({}). Loading from {where_} takes about {:.0} s ({speed_note}); then it runs from memory.",
            gb(inp.ram_available),
            est_load_secs.max(1.0)
        ),
    };

    RunPlan {
        load_mode,
        load_mode_reason,
        load_mode_overridden,
        gpu_layers,
        gpu_layers_reason,
        n_cpu_moe,
        cpu_moe_all,
        moe_reason,
        moe_managed: inp.is_moe && blocks > 0,
        residency,
        streaming,
        args,
        skipped,
        explanation,
        read_mbps,
        rand_read_mbps,
        speed_source,
        est_load_secs,
        est_first_token_secs,
        est_tok_s,
        warnings,
    }
}

/// Merge plan flags into the base `llama-server` arguments: an expert-offload
/// or GPU-layer choice in the plan replaces the base builder's own one.
pub fn apply_plan_args(mut base: Vec<String>, plan: &RunPlan) -> Vec<String> {
    let plan_sets = |names: &[&str]| plan.args.iter().any(|a| names.contains(&a.as_str()));
    let mut strip: Vec<(&str, bool)> = Vec::new(); // (flag, takes value)
    if plan.moe_managed || plan_sets(&["--n-cpu-moe", "--cpu-moe"]) {
        strip.extend([("--n-cpu-moe", true), ("--cpu-moe", false)]);
    }
    if plan_sets(&["-ngl", "--n-gpu-layers", "--gpu-layers"]) {
        strip.extend([("-ngl", true), ("--n-gpu-layers", true), ("--gpu-layers", true)]);
    }
    if plan_sets(&["--load-mode", "--no-mmap", "--mlock", "--direct-io"]) {
        strip.extend([("--load-mode", true), ("--no-mmap", false), ("--mlock", false), ("--mmap", false)]);
    }
    let mut out = Vec::with_capacity(base.len() + plan.args.len());
    let mut i = 0;
    while i < base.len() {
        if let Some((_, takes)) = strip.iter().find(|(f, _)| *f == base[i]) {
            i += if *takes { 2 } else { 1 };
            continue;
        }
        out.push(std::mem::take(&mut base[i]));
        i += 1;
    }
    // Keep `--api-key-file ... --no-webui` last for readability: insert before them.
    let tail_at = out.iter().position(|a| a == "--api-key-file").unwrap_or(out.len());
    for (k, a) in plan.args.iter().enumerate() {
        out.insert(tail_at + k, a.clone());
    }
    out
}

/// `RLIMIT_MEMLOCK` soft limit in bytes (`None` = unlimited or unknown platform).
pub fn memlock_limit() -> Option<u64> {
    #[cfg(unix)]
    {
        let mut rl: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: valid out-pointer.
        if unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut rl) } != 0 {
            return None;
        }
        if rl.rlim_cur == libc::RLIM_INFINITY {
            None
        } else {
            Some(rl.rlim_cur as u64)
        }
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[derive(Serialize, Deserialize)]
struct HelpCacheFile {
    key: String,
    text: String,
}

fn binary_key(binary: &Path) -> String {
    let meta = std::fs::metadata(binary).ok();
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}|{}|{}", binary.display(), meta.map(|m| m.len()).unwrap_or(0), mtime)
}

/// Read `llama-server --help` for `binary` (cached in `<engine dir>/run/server-help.json`
/// by path, size and mtime). Returns empty caps if it cannot be run within 5 s.
pub fn probe_help(dir: &EngineDir, binary: &Path, env: &[(std::ffi::OsString, std::ffi::OsString)]) -> HelpCaps {
    let key = binary_key(binary);
    let cache = dir.run_dir().join("server-help.json");
    if let Ok(bytes) = std::fs::read(&cache) {
        if let Ok(c) = serde_json::from_slice::<HelpCacheFile>(&bytes) {
            if c.key == key {
                return parse_help(&c.text);
            }
        }
    }
    let Some(text) = run_help(binary, env, Duration::from_secs(5)) else {
        return HelpCaps::default();
    };
    let caps = parse_help(&text);
    if !caps.is_empty() {
        let _ = std::fs::create_dir_all(dir.run_dir());
        if let Ok(json) = serde_json::to_vec(&HelpCacheFile { key, text }) {
            let tmp = cache.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &cache);
            }
        }
    }
    caps
}

fn run_help(binary: &Path, env: &[(std::ffi::OsString, std::ffi::OsString)], timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(binary);
    cmd.arg("--help")
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let mut err = child.stderr.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let ereader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                crate::server::terminate_child(&mut child, Duration::from_millis(200));
                return None;
            }
        }
    }
    let mut text = reader.join().ok()?;
    text.push_str(&ereader.join().ok()?);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELP_B12503: &str = include_str!("../fixtures/llama-server-help-b12503.txt");
    /// The pinned build ([`crate::LLAMA_CPP_TAG`]).
    const HELP_B13044: &str = include_str!("../fixtures/llama-server-help-b13044.txt");

    /// Moving the pin must not drop a flag or load mode the planner relies on.
    #[test]
    fn pinned_build_keeps_every_b12503_flag_and_load_mode() {
        assert_eq!(crate::LLAMA_CPP_TAG, "b13044", "refresh fixtures/llama-server-help-<tag>.txt with the pin");
        let old = parse_help(HELP_B12503);
        let new = parse_help(HELP_B13044);
        let lost: Vec<_> = old.flags.difference(&new.flags).collect();
        assert!(lost.is_empty(), "flags gone in b13044: {lost:?}");
        assert_eq!(old.load_modes, new.load_modes);
        for f in ["--fit", "--n-cpu-moe", "--load-mode", "--jinja", "--mmproj"] {
            assert!(new.has(f), "{f} missing from b13044");
        }
    }
    const GIB: u64 = 1024 * 1024 * 1024;

    /// An older-style help text with the classic flags and no `--load-mode`/`--fit`.
    const HELP_LEGACY: &str = "\
-m,    --model FNAME                    model path
--mmap, --no-mmap                       whether to memory-map model (default: enabled)
--mlock                                 force system to keep model in RAM
-ngl,  --gpu-layers, --n-gpu-layers N   number of layers to store in VRAM
-ot,   --override-tensor <tensor name pattern>=<buffer type>,...
";

    fn inputs(model_gib: u64, ram_gib: u64, vram_gib: u64, drive: DriveKind, moe: bool) -> PlanInputs {
        PlanInputs {
            model_bytes: model_gib * GIB,
            kv_bytes: GIB / 2,
            is_moe: moe,
            block_count: Some(48),
            expert_count: if moe { 128 } else { 0 },
            expert_used_count: if moe { 8 } else { 0 },
            drive,
            rotational: drive == DriveKind::Hdd,
            bench: None,
            ram_available: ram_gib * GIB,
            vram_free: vram_gib * GIB,
            has_gpu: vram_gib > 0,
            memlock_limit: None,
        }
    }

    fn flag_names(args: &[String]) -> Vec<&str> {
        args.iter().map(String::as_str).filter(|a| a.starts_with('-')).collect()
    }

    #[test]
    fn parses_captured_help_flags_and_load_modes() {
        let caps = parse_help(HELP_B12503);
        for f in ["--load-mode", "-lm", "-ngl", "--n-gpu-layers", "--gpu-layers", "--n-cpu-moe", "-ncmoe",
            "--cpu-moe", "-ot", "--override-tensor", "--fit", "--rpc", "--jinja", "--flash-attn",
            "--api-key-file", "--no-webui", "--parallel", "--reasoning"] {
            assert!(caps.has(f), "missing {f}");
        }
        for f in ["--mmap", "--no-mmap", "--mlock", "--direct-io"] {
            assert!(!caps.has(f), "{f} is not in b12503");
        }
        let modes: Vec<&str> = caps.load_modes.iter().map(String::as_str).collect();
        assert_eq!(modes, vec!["auto", "dio", "mlock", "mmap", "mmap+mlock", "none"]);

        let legacy = parse_help(HELP_LEGACY);
        assert!(legacy.has("--mmap") && legacy.has("--no-mmap") && legacy.has("--mlock") && legacy.has("-ot"));
        assert!(legacy.load_modes.is_empty());
        assert!(parse_help("").is_empty());
    }

    /// Flag selection table: model size × RAM × VRAM × drive × MoE. Every emitted
    /// flag must exist in the captured `--help`.
    #[test]
    fn flag_selection_table_only_emits_flags_present_in_help() {
        use DriveKind::*;
        use LoadMode::*;
        let caps = parse_help(HELP_B12503);
        let none = RunOverrides::default();
        #[allow(clippy::type_complexity)]
        let table: &[(u64, u64, u64, DriveKind, bool, LoadMode, Residency, &[&str])] = &[
            // model GiB, RAM GiB, VRAM GiB, drive, MoE -> load mode, residency, expected args
            (2, 16, 8, Nvme, false, Mmap, Residency::Vram, &[]),
            (2, 16, 8, Hdd, false, NoMmap, Residency::Vram, &["--load-mode", "none"]),
            (2, 16, 8, Network, false, NoMmap, Residency::Vram, &["--load-mode", "none"]),
            (12, 32, 8, Nvme, false, Mlock, Residency::VramAndRam, &["--load-mode", "mmap+mlock"]),
            (14, 12, 8, Ssd, false, Mmap, Residency::VramAndRam, &[]),
            (30, 16, 8, Nvme, false, Mmap, Residency::StreamFromDrive, &[]),
            (30, 16, 8, Usb, false, Mmap, Residency::StreamFromDrive, &[]),
            (30, 16, 0, Hdd, false, Mmap, Residency::StreamFromDrive, &[]),
            (8, 32, 0, Nvme, false, Mlock, Residency::Ram, &["--load-mode", "mmap+mlock"]),
            (8, 12, 0, Nvme, false, Mmap, Residency::Ram, &[]),
            (17, 32, 8, Nvme, true, Mlock, Residency::VramAndRam, &["--load-mode", "--n-cpu-moe"]),
            (17, 16, 8, Nvme, true, Mmap, Residency::VramAndRam, &["--n-cpu-moe"]),
            (60, 32, 8, Nvme, true, Mmap, Residency::StreamFromDrive, &["--cpu-moe"]),
            (17, 32, 0, Nvme, true, Mmap, Residency::Ram, &[]),
            (3, 16, 8, Nvme, true, Mmap, Residency::Vram, &[]),
        ];
        for (i, &(m, r, v, d, moe, mode, res, expect)) in table.iter().enumerate() {
            let plan = choose_plan(&inputs(m, r, v, d, moe), &none, &caps);
            assert_eq!(plan.load_mode, mode, "row {i}: {plan:?}");
            assert_eq!(plan.residency, res, "row {i}");
            let names = flag_names(&plan.args);
            let exp_names: Vec<&str> = expect.iter().copied().filter(|a| a.starts_with('-')).collect();
            assert_eq!(names, exp_names, "row {i}: {:?}", plan.args);
            for a in &names {
                assert!(caps.has(a), "row {i}: emitted {a} which is not in --help");
            }
            match mode {
                NoMmap => assert!(plan.args.windows(2).any(|w| w == ["--load-mode", "none"]), "row {i}"),
                Mlock => assert!(plan.args.windows(2).any(|w| w == ["--load-mode", "mmap+mlock"]), "row {i}"),
                _ => assert!(!plan.args.contains(&"--load-mode".to_string()), "row {i}"),
            }
            assert!(plan.skipped.is_empty(), "row {i}: {:?}", plan.skipped);
            assert!(plan.gpu_layers.is_none(), "b12503 has --fit: GPU layers stay auto");
            assert_eq!(plan.streaming, res == Residency::StreamFromDrive);
            assert!(!plan.explanation.is_empty());
        }

        // Partial MoE offload picks fewer than all 48 layers.
        let p = choose_plan(&inputs(17, 32, 8, Nvme, true), &none, &caps);
        let n = p.n_cpu_moe.unwrap();
        assert!(n > 0 && n < 48, "n_cpu_moe {n}");
        assert!(p.args.windows(2).any(|w| w[0] == "--n-cpu-moe" && w[1] == n.to_string()));

        // mlock only when the memlock limit allows it.
        let mut limited = inputs(12, 32, 8, Nvme, false);
        limited.memlock_limit = Some(8 * 1024 * 1024);
        assert_eq!(choose_plan(&limited, &none, &caps).load_mode, Mmap);
    }

    #[test]
    fn legacy_and_empty_help_fallbacks_and_overrides() {
        use DriveKind::*;
        let legacy = parse_help(HELP_LEGACY);
        let none = RunOverrides::default();
        let p = choose_plan(&inputs(2, 16, 8, Hdd, false), &none, &legacy);
        assert_eq!(p.args, vec!["--no-mmap", "-ngl", "all"]);
        // No --fit: explicit GPU layers are computed.
        assert_eq!(p.gpu_layers.as_deref(), Some("all"));
        let p = choose_plan(&inputs(12, 32, 8, Nvme, false), &none, &legacy);
        assert!(p.args.contains(&"--mlock".to_string()));
        assert!(p.args.windows(2).any(|w| w[0] == "-ngl"));
        // MoE without --n-cpu-moe falls back to an -ot pattern.
        let p = choose_plan(&inputs(17, 32, 8, Nvme, true), &none, &legacy);
        let ot = p.args.iter().position(|a| a == "-ot").unwrap();
        assert!(p.args[ot + 1].starts_with("blk\\.(0|1|"));
        let p = choose_plan(&inputs(60, 32, 8, Nvme, true), &none, &legacy);
        assert!(p.args.contains(&ALL_EXPERTS_PATTERN.to_string()));

        // Empty caps: nothing optional is emitted; choices are reported as skipped.
        let p = choose_plan(&inputs(2, 16, 8, Hdd, false), &none, &HelpCaps::default());
        assert!(p.args.is_empty());
        assert_eq!(p.skipped.len(), 2, "{:?}", p.skipped);

        // Overrides win, with a warning when unwise.
        let caps = parse_help(HELP_B12503);
        let ov = RunOverrides {
            load_mode: Some(LoadMode::NoMmap),
            gpu_layers: Some("20".into()),
            n_cpu_moe: Some(10),
            cpu_moe: None,
        };
        let p = choose_plan(&inputs(60, 32, 8, Nvme, true), &ov, &caps);
        assert!(p.load_mode_overridden);
        assert!(!p.warnings.is_empty());
        assert_eq!(p.args, vec!["--load-mode", "none", "-ngl", "20", "--n-cpu-moe", "10"]);
        let p = choose_plan(&inputs(2, 16, 8, Nvme, false), &RunOverrides { load_mode: Some(LoadMode::DirectIo), ..Default::default() }, &caps);
        assert_eq!(p.args, vec!["--load-mode", "dio"]);
    }

    #[test]
    fn streaming_estimates_use_benchmark_and_moe_active_share() {
        let caps = parse_help(HELP_B12503);
        let mut inp = inputs(30, 16, 0, DriveKind::Nvme, false);
        inp.bench = Some(BenchResult {
            seq_read_mbps: 3000.0,
            rand_read_mbps: 1500.0,
            rand_4k_iops: 50_000.0,
            method: "o_direct".into(),
            bytes_read: 1,
            elapsed_ms: 1,
            file: "x".into(),
            at_ms: 1,
            write_mbps: None,
        });
        let p = choose_plan(&inp, &RunOverrides::default(), &caps);
        assert_eq!(p.speed_source, "benchmark");
        // resident = 16 GiB - 1 GiB headroom - 0.5 GiB KV - 0.5 GiB overhead = 14 GiB.
        let resident = 14.0 * GIB as f64;
        let model = 30.0 * GIB as f64;
        let expect_tps = 1500.0e6 / (model * (model - resident) / model);
        assert!((p.est_tok_s.unwrap() - expect_tps).abs() < 1e-6, "{:?}", p.est_tok_s);
        assert!((p.est_load_secs - resident / 3000.0e6).abs() < 1e-6);
        assert!(p.explanation.contains("larger than your 17.2 GB free RAM"), "{}", p.explanation);
        assert!(p.explanation.contains("NVMe"));

        let mut moe = inp.clone();
        moe.is_moe = true;
        moe.expert_count = 128;
        moe.expert_used_count = 8;
        let pm = choose_plan(&moe, &RunOverrides::default(), &caps);
        let ratio = pm.est_tok_s.unwrap() / p.est_tok_s.unwrap();
        let active = 0.1 + 0.9 * 8.0 / 128.0;
        assert!((ratio - 1.0 / active).abs() < 1e-6, "MoE reads only active experts per token");

        // Not streaming: no tok/s estimate (memory-bound, not drive-bound).
        let p = choose_plan(&inputs(2, 16, 8, DriveKind::Nvme, false), &RunOverrides::default(), &caps);
        assert!(p.est_tok_s.is_none());
        assert_eq!(p.speed_source, "typical");
    }

    #[test]
    fn apply_plan_replaces_base_expert_flags_and_keeps_tail() {
        let caps = parse_help(HELP_B12503);
        let base: Vec<String> = ["-m", "/m.gguf", "--threads", "8", "--n-cpu-moe", "48", "--api-key-file", "/k", "--no-webui"]
            .iter().map(|s| s.to_string()).collect();
        let plan = choose_plan(&inputs(17, 32, 8, DriveKind::Nvme, true), &RunOverrides::default(), &caps);
        let out = apply_plan_args(base.clone(), &plan);
        assert_eq!(out.iter().filter(|a| *a == "--n-cpu-moe").count(), 1);
        assert_eq!(out.last().unwrap(), "--no-webui");
        let i = out.iter().position(|a| a == "--n-cpu-moe").unwrap();
        assert_eq!(out[i + 1], plan.n_cpu_moe.unwrap().to_string());

        let dense = choose_plan(&inputs(2, 16, 8, DriveKind::Hdd, false), &RunOverrides::default(), &caps);
        let base2: Vec<String> = ["-m", "/m.gguf", "--api-key-file", "/k", "--no-webui"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            apply_plan_args(base2, &dense),
            vec!["-m", "/m.gguf", "--load-mode", "none", "--api-key-file", "/k", "--no-webui"]
        );
    }

    #[test]
    fn probe_help_caches_by_binary_and_survives_bad_binaries() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let bin = tmp.path().join("fake-llama-server");
            std::fs::write(&bin, "#!/bin/sh\nprintf -- '-ngl,  --n-gpu-layers N   layers\\n--no-mmap   no mmap\\n'\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let env: Vec<_> = std::env::vars_os().collect();
            let caps = probe_help(&dir, &bin, &env);
            assert!(caps.has("-ngl") && caps.has("--no-mmap"));
            assert!(dir.run_dir().join("server-help.json").is_file());
            assert_eq!(probe_help(&dir, &bin, &env), caps);

            let hang = tmp.path().join("hang");
            std::fs::write(&hang, "#!/bin/sh\nexec sleep 30\n").unwrap();
            std::fs::set_permissions(&hang, std::fs::Permissions::from_mode(0o755)).unwrap();
            let t = Instant::now();
            assert!(run_help(&hang, &env, Duration::from_millis(300)).is_none());
            assert!(t.elapsed() < Duration::from_secs(3));
        }
        assert!(probe_help(&dir, Path::new("/nonexistent/llama-server"), &[]).is_empty());
    }
}
