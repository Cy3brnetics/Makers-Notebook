import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

class MemStorage {
  m = new Map<string, string>();
  getItem(k: string) {
    return this.m.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.m.set(k, String(v));
  }
  removeItem(k: string) {
    this.m.delete(k);
  }
}

let store: MemStorage;
beforeEach(() => {
  store = new MemStorage();
  vi.stubGlobal("localStorage", store);
});
afterEach(() => vi.unstubAllGlobals());

const load = async () => {
  const mod = await import("./settings.svelte");
  return mod;
};

describe("assistant settings", () => {
  it("defaults when storage is empty", async () => {
    const { loadPrefs, DEFAULTS } = await load();
    expect(loadPrefs()).toEqual(DEFAULTS);
  });

  it("persists each key and reads it back", async () => {
    const { AssistantSettings, loadPrefs } = await load();
    const s = new AssistantSettings();
    s.set("muted", true);
    s.set("rate", 1.5);
    s.set("voice", "en-gb");
    s.set("speakOn", ["alerts", "replies"]);
    s.set("hud", false);
    expect(store.getItem("mn.assistant.muted")).toBe("1");
    expect(store.getItem("mn.assistant.rate")).toBe("1.5");
    expect(store.getItem("mn.assistant.speakOn")).toBe('["alerts","replies"]');
    const p = loadPrefs();
    expect(p).toMatchObject({ muted: true, rate: 1.5, voice: "en-gb", speakOn: ["alerts", "replies"], hud: false });
    expect(s.shouldSpeak("alerts")).toBe(false); // muted
    s.set("muted", false);
    expect(s.shouldSpeak("alerts")).toBe(true);
    expect(s.shouldSpeak("briefings")).toBe(false);
  });

  it("validates junk in storage", async () => {
    const { loadPrefs } = await load();
    store.setItem("mn.assistant.rate", "99");
    store.setItem("mn.assistant.pitch", "abc");
    store.setItem("mn.assistant.backend", "rm -rf");
    store.setItem("mn.assistant.speakOn", '["alerts","evil",3]');
    store.setItem("mn.assistant.avatar", "subway"); // not unlocked
    const p = loadPrefs();
    expect(p.rate).toBe(2);
    expect(p.pitch).toBe(1);
    expect(p.backend).toBe("auto");
    expect(p.speakOn).toEqual(["alerts"]);
    expect(p.avatar).toBe("orb");
  });

  it("survives storage that throws", async () => {
    vi.stubGlobal("localStorage", {
      getItem() {
        throw new Error("denied");
      },
      setItem() {
        throw new Error("denied");
      },
    });
    const { AssistantSettings, loadPrefs, DEFAULTS } = await load();
    expect(loadPrefs()).toEqual(DEFAULTS);
    const s = new AssistantSettings();
    s.set("muted", true);
    expect(s.prefs.muted).toBe(true);
  });

  it("unlocks the egg from the name field, selects it, greets once", async () => {
    const { AssistantSettings, loadPrefs } = await load();
    const s = new AssistantSettings();
    s.set("avatar", "subway");
    expect(s.prefs.avatar).toBe("orb"); // locked
    expect(s.takeGreeting()).toBe(false);
    s.set("name", "Relevant.");
    expect(s.prefs.unlocked).toBe(true);
    expect(s.justUnlocked).toBe(true);
    expect(s.prefs.avatar).toBe("subway");
    expect(store.getItem("mn.assistant.unlocked")).toBe("1");
    expect(s.takeGreeting()).toBe(true);
    expect(s.takeGreeting()).toBe(false);
    expect(loadPrefs()).toMatchObject({ unlocked: true, greeted: true, avatar: "subway" });
    // Still selectable both ways once unlocked.
    s.set("avatar", "orb");
    expect(loadPrefs().avatar).toBe("orb");
  });
});
