import { describe, expect, it } from "vitest";
import { median, sparkPoints } from "./latency";

describe("latency sparkline", () => {
  it("scales values into the box, newest on the right, skipping gaps", () => {
    expect(sparkPoints([100, null, 300], 20, 10)).toBe("0.0,9.0 20.0,1.0");
    expect(sparkPoints([5], 20, 10)).toBe("");
    expect(sparkPoints([2, 2, 2], 10, 10)).toBe("0.0,9.0 5.0,9.0 10.0,9.0");
  });
  it("medians ignore missing values", () => {
    expect(median([null, 3, 1, 2])).toBe(2);
    expect(median([null])).toBeNull();
  });
});
