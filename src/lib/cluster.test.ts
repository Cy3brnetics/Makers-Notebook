import { describe, expect, it } from "vitest";
import {
  DEFAULT_SSH_KEY_PATH,
  formatCopySizeWarning,
  formatLeaseCountdown,
  formatPlanLines,
  formatProbeSummary,
  leaseSelectorValue,
  nodeChatModelRef,
  reconnectNeed,
  nodeFit,
  type NodeProbe,
  type Plan,
} from "./clusterapi";

describe("clusterapi pure helpers", () => {
  it("builds node chat model references and defaults SSH key path", () => {
    expect(DEFAULT_SSH_KEY_PATH).toBe("~/.ssh/id_ed25519");
    expect(nodeChatModelRef("n1", "Qwen3.5-9B:UD-Q4_K_XL")).toBe(
      "node-n1/Qwen3.5-9B:UD-Q4_K_XL",
    );
    expect(nodeChatModelRef("node-n1", "node-n1/Qwen3.5-9B:UD-Q4_K_XL")).toBe(
      "node-n1/Qwen3.5-9B:UD-Q4_K_XL",
    );
  });

  it("formats lease countdowns and selector values", () => {
    const now = 1_700_000_000_000;
    expect(formatLeaseCountdown({ until_ms: null, on_app_exit: true }, now)).toBe(
      "until app exit",
    );
    expect(formatLeaseCountdown({ until_ms: now - 1000, on_app_exit: true }, now)).toBe(
      "expired",
    );
    expect(
      formatLeaseCountdown(
        { until_ms: now + 3 * 3600 * 1000 + 15 * 60 * 1000, on_app_exit: true },
        now,
      ),
    ).toBe("3h 15m left");
    expect(
      formatLeaseCountdown({ until_ms: now + 45 * 1000, on_app_exit: true }, now),
    ).toBe("45s left");

    expect(leaseSelectorValue({ until_ms: null, on_app_exit: true }, now)).toBe("exit");
    expect(
      leaseSelectorValue({ until_ms: now + 3600 * 1000, on_app_exit: true }, now),
    ).toBe("1");
    expect(
      leaseSelectorValue({ until_ms: now + 4 * 3600 * 1000, on_app_exit: true }, now),
    ).toBe("4");
    expect(
      leaseSelectorValue({ until_ms: now + 12 * 3600 * 1000, on_app_exit: true }, now),
    ).toBe("12");
  });

  it("formats probe summaries and copy size warnings", () => {
    expect(formatProbeSummary(null)).toBe("Not probed yet");

    const GIB = 1024 * 1024 * 1024;
    const probe: NodeProbe = {
      os: "Linux",
      arch: "x86_64",
      glibc: "2.39",
      glibc_version: [2, 39],
      cpu_cores: 8,
      ram_total_bytes: 16 * GIB,
      ram_available_bytes: 14 * GIB,
      disk_free_bytes: 80 * GIB,
      gpus: [
        {
          name: "AMD Radeon RX 580",
          vendor: "amd",
          vram_total_bytes: 8 * GIB,
          vram_free_bytes: 8 * GIB,
        },
      ],
      vulkan_loader: false,
      libgomp: true,
      passwordless_sudo: false,
      systemd_user: true,
      wireguard_tools: false,
      pkg_manager: "dnf",
      apt_lists_populated: true,
      supported: true,
      unsupported_reasons: [],
    };
    const summary = formatProbeSummary(probe);
    expect(summary).toContain("Linux x86_64");
    expect(summary).toContain("AMD Radeon RX 580 (8.0 GB VRAM)");
    expect(summary).toContain("glibc 2.39");
    expect(summary).toContain("no sudo");

    const warning = formatCopySizeWarning("Qwen3.5-9B:UD-Q4_K_XL", 5.5 * GIB, 25);
    expect(warning).toContain("Qwen3.5-9B:UD-Q4_K_XL");
    expect(warning).toContain("5.5 GB");
    expect(warning).toContain(".part");
  });

  it("formats plan uploads and exact commands for confirmation display", () => {
    const plan: Plan = {
      uploads: [
        {
          source: "mn-engine",
          dest: "/home/alice/.local/share/makers-notebook-node/bin/mn-engine",
          mode: 0o755,
        },
      ],
      commands: [
        "mkdir -p /home/alice/.local/share/makers-notebook-node/bin /home/alice/.local/share/makers-notebook-node/engine",
        "chmod 0755 /home/alice/.local/share/makers-notebook-node/bin/mn-engine",
      ],
    };
    const lines = formatPlanLines(plan);
    expect(lines[0]).toBe(
      "# upload mn-engine -> /home/alice/.local/share/makers-notebook-node/bin/mn-engine (mode 0755)",
    );
    expect(lines[1]).toContain("mkdir -p");
    expect(lines[2]).toContain("chmod 0755");
  });
});

describe("reconnectNeed", () => {
  const base = { installed: true, online: false, last_error: null as string | null, needs_key_passphrase: false, unknown_host_fingerprint: null as string | null };
  it("asks to unlock the key vault when that is what failed", () => {
    expect(reconnectNeed({ ...base, last_error: "the key vault is locked" }, false)).toBe("vault");
  });
  it("offers a plain reconnect once the vault is open again", () => {
    expect(reconnectNeed({ ...base, last_error: "the key vault is locked" }, true)).toBe("reconnect");
  });
  it("asks for the key file passphrase, and for host key trust, before reconnecting", () => {
    expect(reconnectNeed({ ...base, needs_key_passphrase: true }, true)).toBe("passphrase");
    expect(reconnectNeed({ ...base, unknown_host_fingerprint: "SHA256:x" }, true)).toBe("fingerprint");
  });
  it("offers reconnect for any other offline installed node", () => {
    expect(reconnectNeed({ ...base, last_error: "connection refused" }, true)).toBe("reconnect");
    expect(reconnectNeed(base, false)).toBe("reconnect");
  });
  it("needs nothing when online or not installed", () => {
    expect(reconnectNeed({ ...base, online: true }, false)).toBeNull();
    expect(reconnectNeed({ ...base, installed: false }, false)).toBeNull();
  });
});

describe("nodeFit", () => {
  const GB = 1024 ** 3;
  const probe = { gpus: [{ vram_total_bytes: 8 * GB }], ram_total_bytes: 31 * GB, disk_free_bytes: 236 * GB } as unknown as NodeProbe;
  it("fits on the GPU with room for context", () => {
    expect(nodeFit(5 * GB, probe)).toBe("gpu");
  });
  it("splits across GPU and RAM when bigger than VRAM", () => {
    expect(nodeFit(17 * GB, probe)).toBe("split");
  });
  it("is too big past VRAM plus most of RAM, or the free disk", () => {
    expect(nodeFit(36 * GB, probe)).toBe("too_big");
    expect(nodeFit(5 * GB, { ...probe, disk_free_bytes: 2 * GB } as NodeProbe)).toBe("too_big");
  });
  it("is unknown before a probe", () => {
    expect(nodeFit(5 * GB, null)).toBe("unknown");
  });
});
