import { describe, expect, it, vi } from "vitest";
import { clearOrigins, origins, setShowOrigins, wantOrigin } from "./origins.svelte";

describe("manual / AI tags in the tree", () => {
  it("batches origin requests and caches them while shown", async () => {
    vi.useFakeTimers();
    setShowOrigins(true);
    const fetcher = vi.fn(async (paths: string[]) => paths.map((p) => ({ path: p, last: p.endsWith("ai.c") ? ({ kind: "ai", agent_id: "local/q", display_name: "q", model: null } as const) : null })));
    wantOrigin("src/ai.c", fetcher);
    wantOrigin("src/me.c", fetcher);
    wantOrigin("src/ai.c", fetcher);
    await vi.advanceTimersByTimeAsync(200);
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(fetcher.mock.calls[0][0]).toEqual(["src/ai.c", "src/me.c"]);
    expect(origins.map["src/ai.c"]?.kind).toBe("ai");
    expect(origins.map["src/me.c"]).toBeNull();
    wantOrigin("src/ai.c", fetcher);
    await vi.advanceTimersByTimeAsync(200);
    expect(fetcher).toHaveBeenCalledTimes(1);
    clearOrigins(["src/ai.c"]);
    expect("src/ai.c" in origins.map).toBe(false);
    setShowOrigins(false);
    wantOrigin("src/x.c", fetcher);
    await vi.advanceTimersByTimeAsync(200);
    expect(fetcher).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });
});
