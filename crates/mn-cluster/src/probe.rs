//! Remote hardware and environment probe parsing and support verification (ADR 0025 §2).
//!
//! Runs read-only commands on a candidate node and parses their outputs into a
//! [`NodeProbe`]. Supported nodes are Linux `x86_64` or `aarch64` matching this
//! machine's architecture with `glibc >= 2.39`.

use crate::{ClusterError, Result};
use serde::{Deserialize, Serialize};

/// Minimum glibc version required by the `mn-engine` binary (`2.39`).
pub const MIN_GLIBC: (u32, u32) = (2, 39);

/// Individual read-only probe commands from ADR 0025 §2 and field notes.
pub const PROBE_COMMANDS: &[(&str, &str)] = &[
    ("uname", "uname -sm"),
    ("ldd", "ldd --version 2>&1 || true"),
    ("nproc", "nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1"),
    ("meminfo", "cat /proc/meminfo 2>/dev/null || true"),
    ("df", "df -Pk \"$HOME\" 2>/dev/null || df -Pk . 2>/dev/null || true"),
    (
        "nvidia_smi",
        "nvidia-smi --query-gpu=name,memory.total,memory.free,driver_version --format=csv,noheader,nounits 2>/dev/null || true",
    ),
    (
        "drm",
        "for d in /sys/class/drm/card[0-9]*/device; do [ -d \"$d\" ] || continue; c=$(basename \"$(dirname \"$d\")\"); v=$(cat \"$d/vendor\" 2>/dev/null || true); t=$(cat \"$d/mem_info_vram_total\" 2>/dev/null || echo 0); u=$(cat \"$d/mem_info_vram_used\" 2>/dev/null || echo 0); n=$(cat \"$d/product_name\" 2>/dev/null || true); printf '%s|%s|%s|%s|%s\\n' \"$c\" \"$v\" \"$t\" \"$u\" \"$n\"; done",
    ),
    (
        "vulkan",
        "ls /usr/lib*/libvulkan.so.1 /usr/lib/x86_64-linux-gnu/libvulkan.so.1 /usr/lib/aarch64-linux-gnu/libvulkan.so.1 2>/dev/null || true",
    ),
    (
        "libgomp",
        "if ldconfig -p 2>/dev/null | grep -q libgomp.so.1 || ls /usr/lib*/libgomp.so.1 /usr/lib/*-linux-gnu/libgomp.so.1 2>/dev/null | grep -q libgomp.so.1; then echo yes; else echo no; fi",
    ),
    ("sudo", "if sudo -n true 2>/dev/null; then echo yes; else echo no; fi"),
    (
        "systemd_user",
        "if systemctl --user show-environment >/dev/null 2>&1; then echo yes; else echo no; fi",
    ),
    (
        "wg",
        "if command -v wg >/dev/null 2>&1 && command -v wg-quick >/dev/null 2>&1; then echo yes; else echo no; fi",
    ),
    (
        "pkg_mgr",
        "if command -v apt-get >/dev/null 2>&1; then echo apt; elif command -v dnf >/dev/null 2>&1; then echo dnf; elif command -v pacman >/dev/null 2>&1; then echo pacman; elif command -v zypper >/dev/null 2>&1; then echo zypper; else echo unknown; fi",
    ),
    (
        "apt_lists",
        "if [ -n \"$(ls -A /var/lib/apt/lists 2>/dev/null | grep -v '^lock$' | grep -v '^partial$' | grep -v '^auxfiles$')\" ]; then echo yes; else echo no; fi",
    ),
    ("home", "printf '%s\\n' \"$HOME\""),
];

/// GPU vendor detected on the remote node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

/// One GPU reported by `nvidia-smi` or `/sys/class/drm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbedGpu {
    pub name: String,
    pub vendor: GpuVendor,
    pub vram_total_bytes: u64,
    pub vram_free_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_version: Option<String>,
}

/// System package manager detected on the remote node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageManager {
    Apt,
    Dnf,
    Pacman,
    Zypper,
    #[default]
    Unknown,
}

impl PackageManager {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "apt" | "apt-get" => Self::Apt,
            "dnf" | "yum" => Self::Dnf,
            "pacman" => Self::Pacman,
            "zypper" => Self::Zypper,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Apt => "apt",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Zypper => "zypper",
            Self::Unknown => "unknown",
        }
    }
}

/// Raw stdout collected from the ADR 0025 §2 probe commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeRawOutputs {
    pub uname: String,
    pub ldd: String,
    pub nproc: String,
    pub meminfo: String,
    pub df: String,
    pub nvidia_smi: String,
    pub drm: String,
    pub vulkan: String,
    pub libgomp: String,
    pub sudo: String,
    pub systemd_user: String,
    pub wg: String,
    #[serde(default)]
    pub pkg_mgr: String,
    #[serde(default)]
    pub apt_lists: String,
    #[serde(default)]
    pub home: String,
}

/// Build a single read-only shell script that runs all probe commands with
/// section markers and can be parsed by [`ProbeRawOutputs::from_combined_output`].
pub fn build_probe_script() -> String {
    let mut lines = Vec::new();
    for (key, cmd) in PROBE_COMMANDS {
        lines.push(format!("printf '__MN_PROBE_BEGIN_{key}__\\n'"));
        lines.push((*cmd).to_string());
        lines.push(format!("printf '\\n__MN_PROBE_END_{key}__\\n'"));
    }
    lines.join("\n")
}

impl ProbeRawOutputs {
    /// Parse the stdout of [`build_probe_script`] into individual command outputs.
    pub fn from_combined_output(output: &str) -> Self {
        let extract = |key: &str| -> String {
            let begin_marker = format!("__MN_PROBE_BEGIN_{key}__");
            let end_marker = format!("__MN_PROBE_END_{key}__");
            let Some(start_idx) = output.find(&begin_marker) else {
                return String::new();
            };
            let after_begin = &output[start_idx + begin_marker.len()..];
            let Some(end_idx) = after_begin.find(&end_marker) else {
                return after_begin.trim().to_string();
            };
            after_begin[..end_idx].trim().to_string()
        };

        Self {
            uname: extract("uname"),
            ldd: extract("ldd"),
            nproc: extract("nproc"),
            meminfo: extract("meminfo"),
            df: extract("df"),
            nvidia_smi: extract("nvidia_smi"),
            drm: extract("drm"),
            vulkan: extract("vulkan"),
            libgomp: extract("libgomp"),
            sudo: extract("sudo"),
            systemd_user: extract("systemd_user"),
            wg: extract("wg"),
            pkg_mgr: extract("pkg_mgr"),
            apt_lists: extract("apt_lists"),
            home: extract("home"),
        }
    }
}

/// Parsed hardware and OS capabilities of a remote node (ADR 0025 §2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeProbe {
    pub os: String,
    pub arch: String,
    pub glibc: Option<String>,
    pub glibc_version: Option<(u32, u32)>,
    pub cpu_cores: u32,
    pub ram_total_bytes: u64,
    pub ram_available_bytes: u64,
    pub disk_free_bytes: u64,
    pub gpus: Vec<ProbedGpu>,
    pub vulkan_loader: bool,
    /// True when `ldconfig -p | grep -q libgomp.so.1` succeeded on the node.
    #[serde(default = "default_true")]
    pub libgomp: bool,
    pub passwordless_sudo: bool,
    pub systemd_user: bool,
    pub wireguard_tools: bool,
    #[serde(default)]
    pub pkg_manager: PackageManager,
    /// True when `/var/lib/apt/lists` has package metadata for rootless `apt-get download`.
    #[serde(default = "default_true")]
    pub apt_lists_populated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_dir: Option<String>,
    pub supported: bool,
    #[serde(default)]
    pub unsupported_reasons: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl NodeProbe {
    /// Parse raw probe command outputs and evaluate compatibility against `std::env::consts::ARCH`.
    pub fn from_outputs(raw: &ProbeRawOutputs) -> Self {
        Self::from_outputs_for_arch(raw, std::env::consts::ARCH)
    }

    /// Parse raw probe command outputs and evaluate compatibility against `host_arch`.
    pub fn from_outputs_for_arch(raw: &ProbeRawOutputs, host_arch: &str) -> Self {
        let (os, arch) = parse_uname(&raw.uname).unwrap_or_default();
        let glibc_version = parse_glibc_version(&raw.ldd);
        let glibc = glibc_version.map(|(maj, min)| format!("{maj}.{min}"));
        let cpu_cores = parse_nproc(&raw.nproc).unwrap_or(1);
        let (ram_total_bytes, ram_available_bytes) = parse_meminfo(&raw.meminfo);
        let disk_free_bytes = parse_df_pk(&raw.df).unwrap_or(0);

        let mut gpus = parse_nvidia_smi(&raw.nvidia_smi);
        gpus.extend(parse_drm_gpus(&raw.drm));

        let vulkan_loader = parse_vulkan_loader(&raw.vulkan);
        let libgomp = parse_bool_flag(&raw.libgomp, true);
        let passwordless_sudo = parse_bool_flag(&raw.sudo, false);
        let systemd_user = parse_bool_flag(&raw.systemd_user, false);
        let wireguard_tools = parse_bool_flag(&raw.wg, false);
        let pkg_manager = PackageManager::parse(&raw.pkg_mgr);
        let apt_lists_populated = parse_bool_flag(&raw.apt_lists, true);
        let home_dir = {
            let h = raw.home.lines().next().unwrap_or("").trim();
            (!h.is_empty() && h.starts_with('/')).then(|| h.to_string())
        };

        let mut probe = Self {
            os,
            arch,
            glibc,
            glibc_version,
            cpu_cores,
            ram_total_bytes,
            ram_available_bytes,
            disk_free_bytes,
            gpus,
            vulkan_loader,
            libgomp,
            passwordless_sudo,
            systemd_user,
            wireguard_tools,
            pkg_manager,
            apt_lists_populated,
            home_dir,
            supported: false,
            unsupported_reasons: Vec::new(),
        };
        let reasons = probe.support_reasons(host_arch);
        probe.supported = reasons.is_empty();
        probe.unsupported_reasons = reasons;
        probe
    }

    /// Verify that this node is supported by the current machine's architecture:
    /// Linux only, `x86_64` or `aarch64`, same architecture as this machine, and `glibc >= 2.39`.
    pub fn supported(&self) -> Result<()> {
        self.supported_for_arch(std::env::consts::ARCH)
    }

    /// Verify that this node is supported for a caller running on `host_arch`.
    pub fn supported_for_arch(&self, host_arch: &str) -> Result<()> {
        let reasons = self.support_reasons(host_arch);
        if reasons.is_empty() {
            Ok(())
        } else {
            Err(ClusterError::Unsupported(reasons.join("; ")))
        }
    }

    /// Return all reasons why this node is unsupported (empty when supported).
    pub fn support_reasons(&self, host_arch: &str) -> Vec<String> {
        let mut reasons = Vec::new();
        let os_trimmed = self.os.trim();
        if !os_trimmed.eq_ignore_ascii_case("linux") {
            let label = if os_trimmed.is_empty() {
                "unknown".to_string()
            } else {
                os_trimmed.to_string()
            };
            reasons.push(format!("unsupported OS '{label}': Linux only"));
        }

        let arch_trimmed = self.arch.trim();
        if arch_trimmed != "x86_64" && arch_trimmed != "aarch64" {
            let label = if arch_trimmed.is_empty() {
                "unknown".to_string()
            } else {
                arch_trimmed.to_string()
            };
            reasons.push(format!(
                "unsupported architecture '{label}': only x86_64 and aarch64 are supported"
            ));
        } else if arch_trimmed != host_arch.trim() {
            reasons.push(format!(
                "architecture mismatch: node is {arch_trimmed} but this machine is {}",
                host_arch.trim()
            ));
        }

        match self.glibc_version {
            Some((maj, min)) if (maj, min) >= MIN_GLIBC => {}
            Some((maj, min)) => {
                reasons.push(format!(
                    "glibc {maj}.{min} is too old: glibc >= {}.{} is required",
                    MIN_GLIBC.0, MIN_GLIBC.1
                ));
            }
            None => {
                reasons.push(format!(
                    "glibc version not detected: glibc >= {}.{} is required",
                    MIN_GLIBC.0, MIN_GLIBC.1
                ));
            }
        }

        reasons
    }

    /// True if at least one NVIDIA GPU with a driver was detected.
    pub fn has_nvidia_gpu(&self) -> bool {
        self.gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia)
    }

    /// True if at least one AMD or Intel GPU was detected.
    pub fn has_amd_or_intel_gpu(&self) -> bool {
        self.gpus
            .iter()
            .any(|g| matches!(g.vendor, GpuVendor::Amd | GpuVendor::Intel))
    }

    /// True when an AMD or Intel GPU is present, no Vulkan loader is installed,
    /// and passwordless sudo is not available (triggers user-space Vulkan extraction into `<install_dir>/vk`).
    pub fn needs_userspace_vulkan(&self) -> bool {
        !self.has_nvidia_gpu()
            && self.has_amd_or_intel_gpu()
            && !self.vulkan_loader
            && !self.passwordless_sudo
    }

    /// True when an AMD or Intel GPU is present, no Vulkan loader is installed,
    /// and passwordless sudo is available (installs system Vulkan packages via `sudo`).
    pub fn needs_root_vulkan(&self) -> bool {
        !self.has_nvidia_gpu()
            && self.has_amd_or_intel_gpu()
            && !self.vulkan_loader
            && self.passwordless_sudo
    }

    /// True when `libgomp.so.1` is missing on the node (e.g. minimal Ubuntu 24.04 container).
    pub fn needs_userspace_libgomp(&self) -> bool {
        !self.libgomp
    }

    /// Select the runtime backend to configure on the node (ADR 0025 §3):
    /// - `"cuda"` when an NVIDIA GPU is present;
    /// - `"vulkan"` when a Vulkan loader is present, or when an AMD/Intel GPU
    ///   will get Vulkan installed (either via sudo or user-space `<install_dir>/vk`);
    /// - `"cpu"` otherwise.
    pub fn recommended_backend(&self) -> &'static str {
        if self.has_nvidia_gpu() {
            "cuda"
        } else if self.vulkan_loader
            || (self.has_amd_or_intel_gpu()
                && matches!(
                    self.pkg_manager,
                    PackageManager::Dnf
                        | PackageManager::Apt
                        | PackageManager::Pacman
                        | PackageManager::Zypper
                ))
        {
            "vulkan"
        } else {
            "cpu"
        }
    }

    /// Total VRAM across all detected GPUs (in bytes).
    pub fn total_vram_bytes(&self) -> u64 {
        self.gpus
            .iter()
            .fold(0u64, |acc, g| acc.saturating_add(g.vram_total_bytes))
    }

    /// Free VRAM across all detected GPUs (in bytes).
    pub fn free_vram_bytes(&self) -> u64 {
        self.gpus
            .iter()
            .fold(0u64, |acc, g| acc.saturating_add(g.vram_free_bytes))
    }

    /// Human-readable one-line hardware summary.
    pub fn summary_line(&self) -> String {
        let gib = 1024.0 * 1024.0 * 1024.0;
        let gpu_part = if let Some(g) = self.gpus.first() {
            let vram_gb = g.vram_total_bytes as f64 / gib;
            if self.gpus.len() > 1 {
                format!("{} (+{}) · {:.0} GB VRAM", g.name, self.gpus.len() - 1, vram_gb)
            } else {
                format!("{} · {:.0} GB VRAM", g.name, vram_gb)
            }
        } else {
            "CPU only".to_string()
        };
        let ram_gb = self.ram_total_bytes as f64 / gib;
        let disk_gb = self.disk_free_bytes as f64 / gib;
        let glibc_str = self.glibc.as_deref().unwrap_or("?");
        format!(
            "{} {} · {} · {:.0} GB RAM · {:.0} GB disk free · glibc {}",
            self.os, self.arch, gpu_part, ram_gb, disk_gb, glibc_str
        )
    }
}

fn parse_bool_flag(text: &str, default_when_empty: bool) -> bool {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return default_when_empty;
    }
    matches!(t.as_str(), "yes" | "true" | "1" | "ok")
}

/// Parse `uname -sm` output (e.g. `"Linux x86_64"`) into `(os, arch)`.
pub fn parse_uname(text: &str) -> Option<(String, String)> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut parts = line.split_whitespace();
    let os = parts.next()?.to_string();
    let arch = parts.next()?.to_string();
    Some((os, arch))
}

/// Parse `(major, minor)` glibc version from `ldd --version` output.
/// Returns `None` for non-glibc outputs (such as musl) or empty text.
pub fn parse_glibc_version(ldd_output: &str) -> Option<(u32, u32)> {
    let first_line = ldd_output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lower = first_line.to_ascii_lowercase();
    if lower.contains("musl") {
        return None;
    }
    if !lower.contains("ldd") && !lower.contains("libc") && !lower.contains("glibc") {
        return None;
    }
    // In GNU ldd (`ldd (Ubuntu GLIBC 2.39-0ubuntu8.3) 2.39` or `ldd (GNU libc) 2.39`),
    // the version is the trailing token after the closing parenthesis.
    let candidate_region = match first_line.rfind(')') {
        Some(idx) => &first_line[idx + 1..],
        None => first_line,
    };
    for token in candidate_region.split_whitespace().rev() {
        if let Some(ver) = parse_major_minor(token) {
            return Some(ver);
        }
    }
    for token in first_line.split_whitespace().rev() {
        if let Some(ver) = parse_major_minor(token) {
            return Some(ver);
        }
    }
    None
}

fn parse_major_minor(token: &str) -> Option<(u32, u32)> {
    let clean = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor_raw = parts.next()?;
    let minor_digits: String = minor_raw
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if minor_digits.is_empty() {
        return None;
    }
    let minor = minor_digits.parse::<u32>().ok()?;
    Some((major, minor))
}

/// Parse logical CPU thread count from `nproc` output.
pub fn parse_nproc(text: &str) -> Option<u32> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?
        .parse::<u32>()
        .ok()
        .filter(|&n| n > 0)
}

/// Parse `(ram_total_bytes, ram_available_bytes)` from `/proc/meminfo`.
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let mut total_kib = None;
    let mut avail_kib = None;
    let mut free_kib = 0u64;
    let mut buffers_kib = 0u64;
    let mut cached_kib = 0u64;

    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(num_str) = rest.split_whitespace().next() else {
            continue;
        };
        let Ok(val) = num_str.parse::<u64>() else {
            continue;
        };
        match key.trim() {
            "MemTotal" => total_kib = Some(val),
            "MemAvailable" => avail_kib = Some(val),
            "MemFree" => free_kib = val,
            "Buffers" => buffers_kib = val,
            "Cached" => cached_kib = val,
            _ => {}
        }
    }

    let total = total_kib.unwrap_or(0).saturating_mul(1024);
    let avail = avail_kib
        .unwrap_or_else(|| free_kib + buffers_kib + cached_kib)
        .saturating_mul(1024);
    (total, avail)
}

/// Parse free disk space in bytes from `df -Pk $HOME` output.
pub fn parse_df_pk(text: &str) -> Option<u64> {
    let data_lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Filesystem"))
        .collect();
    if data_lines.is_empty() {
        return None;
    }
    let joined = data_lines.join(" ");
    let cols: Vec<&str> = joined.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let avail_kib = cols[3].parse::<u64>().ok()?;
    Some(avail_kib.saturating_mul(1024))
}

/// Parse `nvidia-smi --query-gpu=name,memory.total,memory.free,driver_version --format=csv,noheader,nounits` output.
pub fn parse_nvidia_smi(text: &str) -> Vec<ProbedGpu> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.contains("NVIDIA-SMI has failed") || line.contains("not found") {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() < 3 {
            continue;
        }
        let name = parts[0].to_string();
        let Ok(total_mib) = parts[1].parse::<u64>() else {
            continue;
        };
        let Ok(free_mib) = parts[2].parse::<u64>() else {
            continue;
        };
        let driver_version = parts
            .get(3)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        out.push(ProbedGpu {
            name,
            vendor: GpuVendor::Nvidia,
            vram_total_bytes: total_mib.saturating_mul(1024 * 1024),
            vram_free_bytes: free_mib.saturating_mul(1024 * 1024),
            driver_version,
        });
    }
    out
}

/// Parse `/sys/class/drm/card*/device` output.
///
/// Accepts either:
/// - structured lines `card0|0x1002|8589934592|536870912|AMD Radeon RX 580`, or
/// - plain byte counts from `/sys/class/drm/card*/device/mem_info_vram_total` (e.g. `8589934592`).
pub fn parse_drm_gpus(text: &str) -> Vec<ProbedGpu> {
    let mut out = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.contains('|') {
            let fields: Vec<&str> = line.split('|').map(str::trim).collect();
            let card = fields.first().copied().unwrap_or("card0");
            let vendor_hex = fields.get(1).copied().unwrap_or("").to_ascii_lowercase();
            let vram_total = fields
                .get(2)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let vram_used = fields
                .get(3)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let product_name = fields.get(4).copied().unwrap_or("");

            let vendor = match vendor_hex.as_str() {
                "0x1002" => GpuVendor::Amd,
                "0x8086" => GpuVendor::Intel,
                "0x10de" => continue, // NVIDIA is reported by nvidia-smi
                _ if vram_total > 0 => GpuVendor::Amd,
                _ => continue,
            };
            if vendor == GpuVendor::Amd && vram_total == 0 {
                continue;
            }
            let name = if !product_name.is_empty() {
                product_name.to_string()
            } else {
                match vendor {
                    GpuVendor::Amd => format!("AMD GPU ({card})"),
                    GpuVendor::Intel => format!("Intel GPU ({card})"),
                    _ => format!("GPU ({card})"),
                }
            };
            out.push(ProbedGpu {
                name,
                vendor,
                vram_total_bytes: vram_total,
                vram_free_bytes: vram_total.saturating_sub(vram_used),
                driver_version: None,
            });
        } else if let Ok(vram_total) = line.parse::<u64>() {
            if vram_total > 0 {
                out.push(ProbedGpu {
                    name: format!("AMD GPU (card{idx})"),
                    vendor: GpuVendor::Amd,
                    vram_total_bytes: vram_total,
                    vram_free_bytes: vram_total,
                    driver_version: None,
                });
            }
        }
    }
    out
}

/// Parse `ls /usr/lib*/libvulkan.so.1 ...` output.
pub fn parse_vulkan_loader(text: &str) -> bool {
    text.lines().any(|l| {
        let t = l.trim();
        t.ends_with("libvulkan.so.1") && !t.contains("No such file") && !t.starts_with("ls:")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_realistic_ldd_outputs_and_refuses_glibc_2_35() {
        let ubuntu_2404 = "\
ldd (Ubuntu GLIBC 2.39-0ubuntu8.3) 2.39
Copyright (C) 2024 Free Software Foundation, Inc.
This is free software; see the source for copying conditions.  There is NO
warranty; not even for MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.
";
        assert_eq!(parse_glibc_version(ubuntu_2404), Some((2, 39)));

        let rocky_10 = "ldd (GNU libc) 2.39\nCopyright (C) 2024 Free Software Foundation, Inc.\n";
        assert_eq!(parse_glibc_version(rocky_10), Some((2, 39)));

        let ubuntu_2204 = "ldd (Ubuntu GLIBC 2.35-0ubuntu3.8) 2.35\n";
        assert_eq!(parse_glibc_version(ubuntu_2204), Some((2, 35)));

        let musl = "musl libc (x86_64)\nVersion 1.2.5\n";
        assert_eq!(parse_glibc_version(musl), None);

        let raw_235 = ProbeRawOutputs {
            uname: "Linux x86_64\n".into(),
            ldd: ubuntu_2204.into(),
            nproc: "8\n".into(),
            meminfo: "MemTotal: 16384000 kB\nMemAvailable: 12000000 kB\n".into(),
            df: "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100000000 20000000 80000000 20% /home\n".into(),
            ..Default::default()
        };
        let probe_235 = NodeProbe::from_outputs_for_arch(&raw_235, "x86_64");
        assert!(!probe_235.supported);
        let err = probe_235.supported_for_arch("x86_64").unwrap_err().to_string();
        assert!(err.contains("2.35"), "expected glibc 2.35 refusal, got: {err}");
        assert!(err.contains("2.39"), "expected glibc 2.39 requirement, got: {err}");
    }

    #[test]
    fn parses_realistic_nvidia_smi_meminfo_df_and_drm_outputs() {
        let smi = "\
NVIDIA GeForce RTX 4090, 24564, 23810, 560.35.03
NVIDIA RTX A6000, 49140, 48500, 560.35.03
";
        let gpus = parse_nvidia_smi(smi);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].name, "NVIDIA GeForce RTX 4090");
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
        assert_eq!(gpus[0].vram_total_bytes, 24564 * 1024 * 1024);
        assert_eq!(gpus[0].vram_free_bytes, 23810 * 1024 * 1024);
        assert_eq!(gpus[0].driver_version.as_deref(), Some("560.35.03"));

        let meminfo = "\
MemTotal:       65764892 kB
MemFree:        12345678 kB
MemAvailable:   54321000 kB
Buffers:          512000 kB
Cached:         38000000 kB
";
        let (total, avail) = parse_meminfo(meminfo);
        assert_eq!(total, 65_764_892 * 1024);
        assert_eq!(avail, 54_321_000 * 1024);

        let df = "\
Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/nvme0n1p2   488386584 123456789 340123456      27% /home
";
        assert_eq!(parse_df_pk(df), Some(340_123_456 * 1024));

        // Rocky Linux 10.2 with AMD RX 580 8 GB
        let drm = "card0|0x1002|8589934592|268435456|Ellesmere [Radeon RX 470/480/570/570X/580/580X/590]\n";
        let amd = parse_drm_gpus(drm);
        assert_eq!(amd.len(), 1);
        assert_eq!(amd[0].vendor, GpuVendor::Amd);
        assert_eq!(amd[0].vram_total_bytes, 8_589_934_592);
        assert_eq!(amd[0].vram_free_bytes, 8_589_934_592 - 268_435_456);
    }

    #[test]
    fn enforces_os_arch_and_cross_arch_checks_and_detects_userspace_vulkan() {
        // macOS refused
        let mac_raw = ProbeRawOutputs {
            uname: "Darwin arm64".into(),
            ldd: "ldd (GNU libc) 2.39".into(),
            ..Default::default()
        };
        let mac_probe = NodeProbe::from_outputs_for_arch(&mac_raw, "aarch64");
        assert!(!mac_probe.supported);
        assert!(mac_probe
            .supported_for_arch("aarch64")
            .unwrap_err()
            .to_string()
            .contains("Linux only"));

        // Cross-arch refused
        let arm_raw = ProbeRawOutputs {
            uname: "Linux aarch64".into(),
            ldd: "ldd (GNU libc) 2.39".into(),
            ..Default::default()
        };
        let arm_probe = NodeProbe::from_outputs_for_arch(&arm_raw, "x86_64");
        assert!(!arm_probe.supported);
        assert!(arm_probe
            .supported_for_arch("x86_64")
            .unwrap_err()
            .to_string()
            .contains("architecture mismatch"));

        // Real node 2: Rocky Linux 10.2, AMD RX 580 8 GB, no sudo, no Vulkan loader
        let rocky_raw = ProbeRawOutputs {
            uname: "Linux x86_64".into(),
            ldd: "ldd (GNU libc) 2.39".into(),
            nproc: "8".into(),
            meminfo: "MemTotal: 16384000 kB\nMemAvailable: 14000000 kB\n".into(),
            df: "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100000000 20000000 80000000 20% /home/user\n".into(),
            drm: "card0|0x1002|8589934592|0|AMD Radeon RX 580\n".into(),
            vulkan: "".into(),
            libgomp: "yes".into(),
            sudo: "no".into(),
            systemd_user: "yes".into(),
            wg: "no".into(),
            pkg_mgr: "dnf".into(),
            home: "/home/tester".into(),
            ..Default::default()
        };
        let rocky = NodeProbe::from_outputs_for_arch(&rocky_raw, "x86_64");
        assert!(rocky.supported);
        assert!(rocky.needs_userspace_vulkan());
        assert!(!rocky.needs_root_vulkan());
        assert_eq!(rocky.recommended_backend(), "vulkan");

        // Probe script round-trip
        let script = build_probe_script();
        assert!(script.contains("uname -sm"));
        assert!(script.contains("ldd --version"));
        assert!(script.contains("nvidia-smi"));
        assert!(script.contains("libgomp.so.1"));
    }
}
