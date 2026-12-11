import { describe, expect, it } from "vitest";

describe("temporary CI failure verification (AC2)", () => {
  it("deliberately fails so the Check aggregator reports failure", () => {
    expect(true).toBe(false);
  });
});
