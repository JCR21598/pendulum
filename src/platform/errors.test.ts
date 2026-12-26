import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { fileProblem, isErrorCode } from "./errors";
import { PlatformError } from "./platform";
import { createTauriPlatform } from "./tauri";

interface Schema {
  $defs: { ErrorCode: { oneOf: { const: string }[] } };
}
const schema = JSON.parse(readFileSync("crates/pendulum-core/schema/contract.schema.json", "utf8")) as Schema;
const codes = schema.$defs.ErrorCode.oneOf.map((variant) => variant.const);

describe("core error codes", () => {
  it("knows every code in the contract, and passes each through the adapter", async () => {
    expect(codes).toContain("isolationUnavailable");
    for (const code of codes) {
      expect(isErrorCode(code), code).toBe(true);
      const platform = createTauriPlatform(() => Promise.reject({ code, message: "why" }), "off");
      await expect(platform.openWorkspace(), code).rejects.toMatchObject({ code, message: "why" });
    }
  });

  it("knows no others, not even names every object has", () => {
    for (const code of ["transport", "unexpectedReply", "somethingNew", "toString", undefined, 3]) {
      expect(isErrorCode(code)).toBe(false);
    }
  });

  it("says what a failure means for the file it was about", () => {
    expect(fileProblem(new PlatformError("changedOnDisk", ""))).toBe("changed");
    expect(fileProblem(new PlatformError("notFound", ""))).toBe("missing");
    expect(fileProblem(new PlatformError("io", ""))).toBe("other");
    expect(fileProblem(new PlatformError("transport", ""))).toBe("other");
    expect(fileProblem(new Error("notFound"))).toBe("other");
  });
});
