//! Hardware probe: GPUs (NVIDIA, AMD sysfs, Apple Silicon), system RAM,
//! logical/physical CPU cores, and Vulkan loader presence (ADR 0024 §5).

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// Standard paths checked for the Vulkan loader (`libvulkan.so.1`) on Linux.
pub const VULKAN_LOADER_PATHS: &[&str] = &[
    "/usr/lib/libvulkan.so.1",
    "/usr/lib64/libvulkan.so.1",
    "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
    "/usr/lib/aarch64-linux-gnu/libvulkan.so.1",
];

/// GPU vendor classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Apple,
    Other,
}

/// One detected GPU and its VRAM capacity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vram_total_bytes: u64,
    pub vram_free_bytes: u64,
}

/// Complete host hardware snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub gpus: Vec<GpuInfo>,
    pub ram_total_bytes: u64,
    pub ram_available_bytes: u64,
    pub cpu_logical_cores: u32,
    pub cpu_physical_cores: u32,
    pub vulkan_loader: bool,
}

impl HardwareInfo {
    /// Probe the current host's GPUs, RAM, CPU cores and Vulkan loader.
    pub fn probe() -> Self {
        let (ram_total_bytes, ram_available_bytes) = probe_ram();
        let cpu_logical_cores = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1)
            .max(1);
        let cpu_physical_cores = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|text| parse_cpuinfo_physical_cores(&text))
            .unwrap_or(cpu_logical_cores)
            .max(1);
        let vulkan_loader = has_vulkan_loader();
        let gpus = probe_gpus(ram_total_bytes, ram_available_bytes);

        Self {
            gpus,
            ram_total_bytes,
            ram_available_bytes,
            cpu_logical_cores,
            cpu_physical_cores,
            vulkan_loader,
        }
    }

    /// Return the GPU with the largest free VRAM (or total VRAM on tie).
    pub fn best_gpu(&self) -> Option<&GpuInfo> {
        self.gpus
            .iter()
            .max_by_key(|g| (g.vram_free_bytes, g.vram_total_bytes))
    }

    /// Free VRAM in bytes on the best GPU, or `0` when no GPU was detected.
    pub fn free_vram_bytes(&self) -> u64 {
        self.best_gpu().map(|g| g.vram_free_bytes).unwrap_or(0)
    }

    /// True when at least one GPU with VRAM is present.
    pub fn has_usable_gpu(&self) -> bool {
        self.best_gpu()
            .is_some_and(|g| g.vram_total_bytes > 0 || g.vram_free_bytes > 0)
    }

    /// One-line human summary (e.g. `"GTX 1660 · 6 GB VRAM (3.8 free) · 31 GB RAM · 12 cores · Vulkan"`).
    pub fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(gpu) = self.best_gpu() {
            let total_gb = gpu.vram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            let free_gb = gpu.vram_free_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            parts.push(format!(
                "{} · {:.0} GB VRAM ({:.1} free)",
                gpu.name, total_gb, free_gb
            ));
        } else {
            parts.push("No GPU".to_string());
        }
        let ram_gb = self.ram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let avail_gb = self.ram_available_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        parts.push(format!("{:.0} GB RAM ({:.1} avail)", ram_gb, avail_gb));
        parts.push(format!(
            "{} cores ({} threads)",
            self.cpu_physical_cores, self.cpu_logical_cores
        ));
        if self.vulkan_loader {
            parts.push("Vulkan".to_string());
        } else if cfg!(target_os = "macos") {
            parts.push("Metal".to_string());
        } else {
            parts.push("CPU".to_string());
        }
        parts.join(" · ")
    }
}

/// True when `libvulkan.so.1` exists in any standard library directory.
pub fn has_vulkan_loader() -> bool {
    VULKAN_LOADER_PATHS.iter().any(|p| Path::new(p).exists())
}

fn probe_ram() -> (u64, u64) {
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        let (total, avail) = parse_meminfo(&text);
        if total > 0 {
            return (total, avail);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("sysctl").args(["-n", "hw.memsize"]).output() {
            if let Ok(s) = String::from_utf8(out.stdout) {
                if let Ok(total) = s.trim().parse::<u64>() {
                    return (total, total * 3 / 4);
                }
            }
        }
    }
    (0, 0)
}

/// Parse `MemTotal` and `MemAvailable` (in bytes) from `/proc/meminfo` text.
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

/// Parse physical core count from `/proc/cpuinfo` by counting distinct
/// `(physical id, core id)` pairs, falling back to `cpu cores` when present.
pub fn parse_cpuinfo_physical_cores(text: &str) -> Option<u32> {
    let mut pairs: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut current_phys: Option<u32> = None;
    let mut current_core: Option<u32> = None;
    let mut cpu_cores_field: Option<u32> = None;
    let mut processor_count: u32 = 0;

    let flush = |phys: &mut Option<u32>, core: &mut Option<u32>, set: &mut BTreeSet<(u32, u32)>| {
        if let (Some(p), Some(c)) = (*phys, *core) {
            set.insert((p, c));
        }
        *phys = None;
        *core = None;
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut current_phys, &mut current_core, &mut pairs);
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        match k {
            "processor" => {
                flush(&mut current_phys, &mut current_core, &mut pairs);
                processor_count += 1;
            }
            "physical id" => current_phys = v.parse::<u32>().ok(),
            "core id" => current_core = v.parse::<u32>().ok(),
            "cpu cores" if cpu_cores_field.is_none() => cpu_cores_field = v.parse::<u32>().ok(),
            _ => {}
        }
    }
    flush(&mut current_phys, &mut current_core, &mut pairs);

    if !pairs.is_empty() {
        Some(pairs.len() as u32)
    } else if let Some(cores) = cpu_cores_field.filter(|&c| c > 0) {
        Some(cores)
    } else if processor_count > 0 {
        Some(processor_count)
    } else {
        None
    }
}

/// Parse `nvidia-smi --query-gpu=name,memory.total,memory.free --format=csv,noheader,nounits` output.
pub fn parse_nvidia_smi(text: &str) -> Vec<GpuInfo> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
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
        out.push(GpuInfo {
            name,
            vendor: GpuVendor::Nvidia,
            vram_total_bytes: total_mib.saturating_mul(1024 * 1024),
            vram_free_bytes: free_mib.saturating_mul(1024 * 1024),
        });
    }
    out
}

/// Probe AMD GPUs from a sysfs DRM class directory (`/sys/class/drm`).
pub fn probe_amd_drm(drm_root: &Path) -> Vec<GpuInfo> {
    let Ok(entries) = std::fs::read_dir(drm_root) else {
        return Vec::new();
    };
    let mut cards: Vec<_> = entries.flatten().collect();
    cards.sort_by_key(|e| e.file_name());

    let mut out = Vec::new();
    for entry in cards {
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        // Match only `card0`, `card1`, etc., not connector subdirs like `card0-DP-1`.
        let Some( digits ) = name_str.strip_prefix("card") else {
            continue;
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let dev_dir = entry.path().join("device");
        let total_path = dev_dir.join("mem_info_vram_total");
        let used_path = dev_dir.join("mem_info_vram_used");
        let Ok(total_str) = std::fs::read_to_string(&total_path) else {
            continue;
        };
        let Ok(total) = total_str.trim().parse::<u64>() else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let used = std::fs::read_to_string(&used_path)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let free = total.saturating_sub(used);
        let gpu_name = std::fs::read_to_string(dev_dir.join("product_name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("AMD GPU ({name_str})"));
        out.push(GpuInfo {
            name: gpu_name,
            vendor: GpuVendor::Amd,
            vram_total_bytes: total,
            vram_free_bytes: free,
        });
    }
    out
}

fn probe_gpus(ram_total_bytes: u64, ram_available_bytes: u64) -> Vec<GpuInfo> {
    let mut gpus = Vec::new();

    if let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,memory.free",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            gpus.extend(parse_nvidia_smi(&text));
        }
    }

    gpus.extend(probe_amd_drm(Path::new("/sys/class/drm")));

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if gpus.is_empty() && ram_total_bytes > 0 {
        gpus.push(GpuInfo {
            name: "Apple Silicon Unified Memory".to_string(),
            vendor: GpuVendor::Apple,
            vram_total_bytes: ram_total_bytes,
            vram_free_bytes: ram_available_bytes,
        });
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let _ = (ram_total_bytes, ram_available_bytes);

    gpus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_and_cpuinfo_and_nvidia_smi() {
        let mem = "MemTotal:       32645120 kB\nMemFree:         2000000 kB\nMemAvailable:   24117248 kB\n";
        let (total, avail) = parse_meminfo(mem);
        assert_eq!(total, 32645120 * 1024);
        assert_eq!(avail, 24117248 * 1024);

        let cpu = "\
processor\t: 0
physical id\t: 0
core id\t\t: 0

processor\t: 1
physical id\t: 0
core id\t\t: 0

processor\t: 2
physical id\t: 0
core id\t\t: 1

processor\t: 3
physical id\t: 0
core id\t\t: 2
";
        assert_eq!(parse_cpuinfo_physical_cores(cpu), Some(3));

        let smi = "NVIDIA GeForce GTX 1660, 6144, 3890\n";
        let gpus = parse_nvidia_smi(smi);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name, "NVIDIA GeForce GTX 1660");
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
        assert_eq!(gpus[0].vram_total_bytes, 6144 * 1024 * 1024);
        assert_eq!(gpus[0].vram_free_bytes, 3890 * 1024 * 1024);
    }

    #[test]
    fn probes_amd_sysfs_layout() {
        let dir = tempfile::tempdir().unwrap();
        let card0 = dir.path().join("card0/device");
        std::fs::create_dir_all(&card0).unwrap();
        std::fs::write(card0.join("mem_info_vram_total"), "17163091968\n").unwrap();
        std::fs::write(card0.join("mem_info_vram_used"), "1073741824\n").unwrap();
        std::fs::write(card0.join("product_name"), "Radeon RX 7800 XT\n").unwrap();

        // Connector dir must be ignored.
        std::fs::create_dir_all(dir.path().join("card0-DP-1")).unwrap();

        let gpus = probe_amd_drm(dir.path());
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name, "Radeon RX 7800 XT");
        assert_eq!(gpus[0].vendor, GpuVendor::Amd);
        assert_eq!(gpus[0].vram_total_bytes, 17_163_091_968);
        assert_eq!(gpus[0].vram_free_bytes, 16_089_350_144);
    }
}
