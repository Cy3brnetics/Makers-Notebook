import { describe, expect, it } from "vitest";
import { instanceId, instanceRef } from "./providers";
import { agentLabel } from "./picker";
import type { ProviderInstanceConfig } from "./types";

const inst = (id: string, kind: string): ProviderInstanceConfig => ({
  id,
  kind,
  display_name: id,
  enabled: true,
  binary_path: null,
  home_path: null,
  shadow_home_path: null,
  launch_args: "",
  default_model: null,
  env_vars: [],
});

describe("provider instances", () => {
  it("ids come from the display name and stay unique", () => {
    expect(instanceId("Claude Work", "claude-code", [])).toBe("claude-work");
    expect(instanceId("Claude Work", "claude-code", ["claude-work"])).toBe("claude-work-2");
    expect(instanceId("", "codex", ["codex"])).toBe("codex-2");
    expect(instanceId("  !!", "custom", [])).toBe("custom");
  });

  it("refs name the instance unless it is a kind's default", () => {
    expect(instanceRef(inst("claude-code", "claude-code"))).toBe("claude-code");
    expect(instanceRef(inst("claude-work", "claude-code"))).toBe("claude-code@claude-work");
    expect(instanceRef(inst("opencode", "custom"))).toBe("custom@opencode");
  });

  it("labels instance refs", () => {
    expect(agentLabel("claude-code@claude-work")).toBe("claude-work (Claude Code)");
    expect(agentLabel("claude-code@claude-work:opus")).toBe("claude-work (Claude Code, opus)");
    expect(agentLabel("custom@opencode")).toBe("opencode (Custom CLI)");
  });
});
