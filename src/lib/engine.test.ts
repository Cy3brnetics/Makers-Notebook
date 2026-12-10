import { describe, expect, it } from "vitest";
import {
  engineChatModelRef,
  fitBadge,
  formatBytes,
  formatHardwareLine,
  progressPercent,
  type HardwareInfo,
} from "./engineapi";
import { DEFAULT_KEYMAP, conflicts } from "./keymap";
import { columnLabel, columnsFrom } from "./state.svelte";
import { SINGLETON_KINDS, actionProblem } from "./uiinspect";

describe("engineapi pure helpers", () => {
  it("formats byte sizes cleanly across B, KB, MB and GB", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(-50)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(4096)).toBe("4 KB");
    expect(formatBytes(37 * 1024 * 1024)).toBe("37.0 MB");
    expect(formatBytes(250 * 1024 * 1024)).toBe("250 MB");
    expect(formatBytes(2_912_109_728)).toBe("2.71 GB");
    expect(formatBytes(17_665_334_432)).toBe("16.5 GB");
  });

  it("maps hardware fit verdicts to badges and tones", () => {
    expect(fitBadge("gpu")).toEqual({
      verdict: "gpu",
      label: "GPU",
      tone: "ok",
      title: "Fits completely in free GPU VRAM (with a 512 MiB safety margin)",
    });
    expect(fitBadge("split")).toEqual({
      verdict: "split",
      label: "Split",
      tone: "amber",
      title: "Shared across GPU VRAM and system RAM (or MoE experts on CPU)",
    });
    expect(fitBadge("cpu")).toEqual({
      verdict: "cpu",
      label: "CPU",
      tone: "dim",
      title: "Runs on CPU in available system RAM",
    });
    expect(fitBadge("too_big")).toEqual({
      verdict: "too_big",
      label: "Too big",
      tone: "bad",
      title: "Exceeds available VRAM and system RAM",
    });
  });

  it("formats one-line hardware summary from probe data or prebuilt summary", () => {
    expect(formatHardwareLine(null)).toBe("Probing hardware…");

    const GIB = 1024 * 1024 * 1024;
    const hwWithSummary: HardwareInfo = {
      gpus: [],
      ram_total_bytes: 32 * GIB,
      ram_available_bytes: 24 * GIB,
      cpu_logical_cores: 24,
      cpu_physical_cores: 12,
      vulkan_loader: true,
      summary: "GTX 1660 · 6 GB VRAM (3.8 free) · 31 GB RAM · 12 cores · Vulkan",
    };
    expect(formatHardwareLine(hwWithSummary)).toBe(
      "GTX 1660 · 6 GB VRAM (3.8 free) · 31 GB RAM · 12 cores · Vulkan",
    );

    const hwFallback: HardwareInfo = {
      gpus: [
        {
          name: "GTX 1660",
          vendor: "nvidia",
          vram_total_bytes: 6 * GIB,
          vram_free_bytes: Math.round(3.8 * GIB),
        },
      ],
      ram_total_bytes: 31 * GIB,
      ram_available_bytes: 24 * GIB,
      cpu_logical_cores: 24,
      cpu_physical_cores: 12,
      vulkan_loader: true,
    };
    expect(formatHardwareLine(hwFallback)).toBe(
      "GTX 1660 · 6 GB VRAM (3.8 free) · 31 GB RAM · 12 cores · Vulkan",
    );
  });

  it("computes clamped progress percentages and chat model references", () => {
    expect(progressPercent(0, 1000)).toBe(0);
    expect(progressPercent(500, 1000)).toBe(50);
    expect(progressPercent(1500, 1000)).toBe(100);
    expect(progressPercent(100, 0)).toBe(0);

    expect(engineChatModelRef("Qwen3.5-4B:UD-Q4_K_XL")).toBe("engine/Qwen3.5-4B:UD-Q4_K_XL");
    expect(engineChatModelRef("engine/Qwen3.5-4B:UD-Q4_K_XL")).toBe(
      "engine/Qwen3.5-4B:UD-Q4_K_XL",
    );
  });

  it("registers engine.open shortcut and engine column kind end to end", () => {
    expect(DEFAULT_KEYMAP["engine.open"]).toBe("Ctrl+K ;");
    expect(conflicts(DEFAULT_KEYMAP)).toEqual([]);
    expect(SINGLETON_KINDS).toContain("engine");
    expect(actionProblem("engine.open", Object.keys(DEFAULT_KEYMAP))).toBeNull();

    const cols = columnsFrom({
      version: 1,
      focused: 0,
      columns: [{ kind: "engine" }],
    });
    expect(cols).toHaveLength(1);
    expect(cols[0].kind).toBe("engine");
    expect(columnLabel(cols[0])).toBe("Models");
  });
});
