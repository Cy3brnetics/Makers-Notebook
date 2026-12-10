//! Model memory estimation and hardware fit verdicts (ADR 0024 §5).

use crate::catalog::CatalogEntry;
use crate::gguf::GgufMetadata;
use crate::hw::HardwareInfo;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Runtime overhead added to model weights and KV cache (0.5 GiB = 512 MiB).
pub const OVERHEAD_BYTES: u64 = 512 * 1024 * 1024;
/// Free VRAM safety margin required for full GPU offload (512 MiB).
pub const VRAM_SAFETY_MARGIN_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum context length used for KV estimation unless overridden.
pub const MAX_FIT_CTX: u32 = 16384;

/// How a model fits on the detected hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitVerdict {
    /// Fits completely in free GPU VRAM (with a 512 MiB margin).
    Gpu,
    /// Shared across GPU VRAM and system RAM (or MoE experts on CPU).
    Split,
    /// No usable GPU; fits in available system RAM.
    Cpu,
    /// Exceeds available memory.
    TooBig,
}

impl FitVerdict {
    /// Snake-case verdict label (`"gpu" | "split" | "cpu" | "too_big"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Split => "split",
            Self::Cpu => "cpu",
            Self::TooBig => "too_big",
        }
    }
}

impl fmt::Display for FitVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Breakdown of estimated memory needed and resulting fit verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FitEstimate {
    pub file_bytes: u64,
    pub kv_bytes: u64,
    pub overhead_bytes: u64,
    pub need_bytes: u64,
    pub verdict: FitVerdict,
}

/// Estimate KV cache bytes from GGUF metadata and `catalog_ctx`.
///
/// Formula: `2 * block_count * ctx * (embedding_length / head_count * head_count_kv) * 2 bytes`
/// with `ctx = min(catalog_ctx, 16384)`. When metadata is absent or incomplete,
/// returns 10% of `file_bytes`.
pub fn estimate_kv_bytes(
    file_bytes: u64,
    catalog_ctx: Option<u32>,
    meta: Option<&GgufMetadata>,
) -> u64 {
    let ctx = catalog_ctx.unwrap_or(MAX_FIT_CTX).min(MAX_FIT_CTX) as u64;
    if let Some(m) = meta {
        if let (Some(blocks), Some(embd), Some(heads)) =
            (m.block_count, m.embedding_length, m.head_count)
        {
            if heads > 0 && blocks > 0 && embd > 0 {
                let heads_kv = m.head_count_kv.unwrap_or(heads) as u64;
                let head_dim = (embd as u64) / (heads as u64);
                let kv_dim = head_dim.saturating_mul(heads_kv);
                return 2u64
                    .saturating_mul(blocks as u64)
                    .saturating_mul(ctx)
                    .saturating_mul(kv_dim)
                    .saturating_mul(2);
            }
        }
    }
    file_bytes / 10
}

/// Compute the memory requirement and fit verdict for a model.
pub fn evaluate_fit(
    file_bytes: u64,
    catalog_ctx: Option<u32>,
    meta: Option<&GgufMetadata>,
    hw: &HardwareInfo,
) -> FitEstimate {
    let kv_bytes = estimate_kv_bytes(file_bytes, catalog_ctx, meta);
    let overhead_bytes = OVERHEAD_BYTES;
    let need_bytes = file_bytes
        .saturating_add(kv_bytes)
        .saturating_add(overhead_bytes);

    let verdict = if hw.has_usable_gpu() {
        let free_vram = hw.free_vram_bytes();
        if free_vram >= VRAM_SAFETY_MARGIN_BYTES
            && need_bytes <= free_vram - VRAM_SAFETY_MARGIN_BYTES
        {
            FitVerdict::Gpu
        } else if need_bytes <= free_vram.saturating_add(hw.ram_available_bytes) {
            FitVerdict::Split
        } else {
            FitVerdict::TooBig
        }
    } else if need_bytes <= hw.ram_available_bytes {
        FitVerdict::Cpu
    } else {
        FitVerdict::TooBig
    };

    FitEstimate {
        file_bytes,
        kv_bytes,
        overhead_bytes,
        need_bytes,
        verdict,
    }
}

/// Evaluate fit for a catalog entry against `hw` (without local GGUF metadata).
pub fn evaluate_catalog_entry(entry: &CatalogEntry, hw: &HardwareInfo) -> FitEstimate {
    evaluate_fit(entry.bytes, Some(entry.ctx), None, hw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::{GpuInfo, GpuVendor};

    const GIB: u64 = 1024 * 1024 * 1024;

    fn hw_with_gpu(vram_free_gib: u64, ram_avail_gib: u64) -> HardwareInfo {
        HardwareInfo {
            gpus: vec![GpuInfo {
                name: "Test GPU".into(),
                vendor: GpuVendor::Nvidia,
                vram_total_bytes: vram_free_gib * GIB,
                vram_free_bytes: vram_free_gib * GIB,
            }],
            ram_total_bytes: ram_avail_gib * GIB,
            ram_available_bytes: ram_avail_gib * GIB,
            cpu_logical_cores: 16,
            cpu_physical_cores: 8,
            vulkan_loader: true,
        }
    }

    fn hw_cpu_only(ram_avail_gib: u64) -> HardwareInfo {
        HardwareInfo {
            gpus: Vec::new(),
            ram_total_bytes: ram_avail_gib * GIB,
            ram_available_bytes: ram_avail_gib * GIB,
            cpu_logical_cores: 16,
            cpu_physical_cores: 8,
            vulkan_loader: false,
        }
    }

    #[test]
    fn kv_estimate_uses_gguf_metadata_or_ten_percent_fallback() {
        let meta = GgufMetadata {
            block_count: Some(36),
            embedding_length: Some(2560),
            head_count: Some(32),
            head_count_kv: Some(8),
            ..Default::default()
        };
        // 2 * 36 * 16384 * (2560 / 32 * 8) * 2 = 72 * 16384 * 640 * 2 = 1,509,949,440
        let kv = estimate_kv_bytes(3 * GIB, Some(32768), Some(&meta));
        assert_eq!(kv, 1_509_949_440);

        // Fallback when metadata is missing: 10% of file size.
        let fallback = estimate_kv_bytes(2_912_109_728, Some(32768), None);
        assert_eq!(fallback, 291_210_972);
    }

    #[test]
    fn verdicts_gpu_split_cpu_and_too_big() {
        // 3 GiB model -> need ~ 3.3 GiB + 0.5 GiB = 3.8 GiB.
        // 1. Fits on 8 GiB GPU.
        let est_gpu = evaluate_fit(3 * GIB, Some(16384), None, &hw_with_gpu(8, 16));
        assert_eq!(est_gpu.verdict, FitVerdict::Gpu);

        // 2. 12 GiB model on 6 GiB GPU + 24 GiB RAM -> Split.
        let est_split = evaluate_fit(12 * GIB, Some(16384), None, &hw_with_gpu(6, 24));
        assert_eq!(est_split.verdict, FitVerdict::Split);

        // 3. 3 GiB model on CPU-only with 16 GiB RAM -> Cpu.
        let est_cpu = evaluate_fit(3 * GIB, Some(16384), None, &hw_cpu_only(16));
        assert_eq!(est_cpu.verdict, FitVerdict::Cpu);

        // 4. 20 GiB model on 6 GiB GPU + 8 GiB RAM -> TooBig.
        let est_too_big = evaluate_fit(20 * GIB, Some(16384), None, &hw_with_gpu(6, 8));
        assert_eq!(est_too_big.verdict, FitVerdict::TooBig);

        // 5. 20 GiB model on CPU-only with 8 GiB RAM -> TooBig.
        let est_too_big_cpu = evaluate_fit(20 * GIB, Some(16384), None, &hw_cpu_only(8));
        assert_eq!(est_too_big_cpu.verdict, FitVerdict::TooBig);
    }
}
