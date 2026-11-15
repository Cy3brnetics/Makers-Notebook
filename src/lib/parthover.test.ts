import { describe, expect, it } from "vitest";
import { skuAt } from "./parthover";

describe("skuAt", () => {
  it("finds the reference under the cursor", () => {
    const l = "- @part-sku(R-10K) x4 and @part-sku( U1 , 2)";
    expect(skuAt(l, 5)?.sku).toBe("R-10K");
    expect(skuAt(l, 30)?.sku).toBe("U1");
    expect(skuAt(l, 22)).toBeNull();
    expect(skuAt("no refs", 2)).toBeNull();
  });
});
