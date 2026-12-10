import { describe, expect, it } from "vitest";
import { approvalReason } from "./approval";

describe("approval reason", () => {
  it("turns the guard's reason into one sentence", () => {
    expect(approvalReason({ reason: "this turn read web page example.com; confirm before 'edit_file' changes anything" })).toBe(
      "Approval required because this turn read web page example.com; confirm before 'edit_file' changes anything.",
    );
    expect(approvalReason({ reason: "Because the turn read a download." })).toBe("Approval required because the turn read a download.");
    expect(approvalReason({ reason: "This turn read web page example.com" })).toBe("Approval required because this turn read web page example.com.");
  });

  it("keeps a reason that is already about approval", () => {
    expect(approvalReason({ reason: "Approval required: untrusted content in this turn" })).toBe("Approval required: untrusted content in this turn.");
  });

  it("shows nothing without a reason", () => {
    expect(approvalReason({ reason: null })).toBeNull();
    expect(approvalReason({})).toBeNull();
    expect(approvalReason({ reason: "   " })).toBeNull();
  });

  it("keeps acronyms and names as written", () => {
    expect(approvalReason({ reason: "MCP server 'x' asked for it" })).toBe("Approval required because MCP server 'x' asked for it.");
  });
});
