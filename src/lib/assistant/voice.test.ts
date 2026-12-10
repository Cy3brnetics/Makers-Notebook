import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

import { base64ToBytes, voiceApi } from "./voiceapi";
import { AssistantSettings } from "./settings.svelte";
import { AssistantVoice, type AudioLike } from "./voice.svelte";

beforeEach(() => {
  invoke.mockReset();
  vi.useFakeTimers();
});
afterEach(() => vi.useRealTimers());

describe("voice api wrapper", () => {
  it("sends the documented command names and args", async () => {
    invoke.mockResolvedValue({});
    await voiceApi.speak("Build passed", { voice: "en-gb", rate: 1.2 });
    expect(invoke).toHaveBeenLastCalledWith("voice_speak", { text: "Build passed", backend: null, voice: "en-gb", rate: 1.2, pitch: 1, purpose: null });
    await voiceApi.status();
    expect(invoke).toHaveBeenLastCalledWith("voice_status");
    await voiceApi.voices("piper");
    expect(invoke).toHaveBeenLastCalledWith("voice_voices", { backend: "piper" });
    await voiceApi.downloadPlan("piper");
    expect(invoke).toHaveBeenLastCalledWith("voice_download_plan", { kind: "piper" });
    await voiceApi.pttStart(42);
    expect(invoke).toHaveBeenLastCalledWith("voice_ptt_start", { pressId: 42 });
  });

  it("decodes base64", () => {
    expect([...base64ToBytes("UklGRg==")]).toEqual([82, 73, 70, 70]);
  });
});

function fakeAudio() {
  const a: AudioLike & { played: boolean } = {
    currentTime: 0,
    played: false,
    onended: null,
    onerror: null,
    play() {
      a.played = true;
      return Promise.resolve();
    },
    pause() {},
  };
  return a;
}

describe("assistant voice runtime", () => {
  const result = { spoken: "Build passed", envelope: [0, 0.2, 0.4, 0.1], frame_ms: 20, duration_ms: 80, sample_rate: 22050, cached: false, wav_b64: "UklGRg==" };

  it("speaks, drives the envelope, and returns to idle", async () => {
    const audio = fakeAudio();
    const api = { speak: vi.fn().mockResolvedValue(result) };
    const settings = new AssistantSettings();
    settings.set("speakOn", ["replies"]);
    const v = new AssistantVoice({ api, settings, makeAudio: () => ({ audio, revoke: () => {} }) });
    await v.say("**Build** passed", "replies");
    expect(api.speak).toHaveBeenCalledOnce();
    expect(v.mode).toBe("speaking");
    expect(audio.played).toBe(true);
    audio.currentTime = 0.05;
    expect(v.level()).toBe(0.4);
    audio.onended?.();
    expect(v.mode).toBe("idle");
    expect(v.level()).toBe(0);
  });

  it("respects mute and the per-kind switches but keeps the last line", async () => {
    const api = { speak: vi.fn().mockResolvedValue(result) };
    const settings = new AssistantSettings();
    settings.set("speakOn", ["alerts"]);
    const v = new AssistantVoice({ api, settings, makeAudio: () => null });
    await v.say("A long reply", "replies");
    expect(api.speak).not.toHaveBeenCalled();
    expect(v.lastLine).toBe("A long reply");
    settings.set("muted", true);
    await v.say("Overcurrent on channel 2", "alerts");
    expect(api.speak).not.toHaveBeenCalled();
    expect(v.mode).toBe("alert"); // alerts still flare
    vi.advanceTimersByTime(2000);
    expect(v.mode).toBe("idle");
  });

  it("falls back to a synthetic envelope without the engine", async () => {
    const api = { speak: vi.fn().mockRejectedValue("no such command") };
    const settings = new AssistantSettings();
    settings.set("muted", false);
    let t = 0;
    const v = new AssistantVoice({ api, settings, makeAudio: () => null, now: () => t });
    await v.speakNow("Hello there");
    expect(v.mode).toBe("speaking");
    t = 100;
    expect(v.level()).toBeGreaterThan(0);
    vi.advanceTimersByTime(5000);
    expect(v.mode).toBe("idle");
  });
});
