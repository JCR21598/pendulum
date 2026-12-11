import { describe, expect, it, vi } from "vitest";
import type { Request, Response } from "./bindings";
import { PlatformError } from "./platform";
import { sampleWorkspace } from "../test/fakePlatform";
import { createTauriPlatform, type Invoke } from "./tauri";

const pdfBytes = new TextEncoder().encode("%PDF-1.7\n%%EOF");

function fakeInvoke(reply: (request: Request) => unknown): { invoke: Invoke; calls: Array<[string, unknown]> } {
  const calls: Array<[string, unknown]> = [];
  const invoke: Invoke = async (cmd, args) => {
    calls.push([cmd, args]);
    return reply((args as { request: Request }).request);
  };
  return { invoke, calls };
}

async function rejection(promise: Promise<unknown>): Promise<PlatformError> {
  const error = await promise.then(
    () => {
      throw new Error("expected a rejection");
    },
    (e: unknown) => e,
  );
  expect(error).toBeInstanceOf(PlatformError);
  return error as PlatformError;
}

describe("Tauri platform adapter", () => {
  it("sends typed requests through the single core command", async () => {
    const workspace = { kind: "workspace", data: sampleWorkspace() } satisfies Response;
    const { invoke, calls } = fakeInvoke(() => workspace);
    const platform = createTauriPlatform(invoke, "off");

    await expect(platform.openWorkspace()).resolves.toEqual(workspace.data);
    expect(calls).toEqual([["core_call", { request: { command: "workspace.open" } }]]);
  });

  it("reads text with the path as its only argument", async () => {
    const { invoke, calls } = fakeInvoke(() => ({ kind: "text", data: { path: "main.tex", text: "\\documentclass{article}" } }));
    const platform = createTauriPlatform(invoke, "off");

    await expect(platform.readText("main.tex")).resolves.toEqual({ path: "main.tex", text: "\\documentclass{article}" });
    expect(calls[0]).toEqual(["core_call", { request: { command: "file.readText", args: { path: "main.tex" } } }]);
  });

  it("returns PDF bytes from a raw binary reply", async () => {
    const { invoke } = fakeInvoke(() => pdfBytes.buffer.slice(0));
    const bytes = await createTauriPlatform(invoke, "off").readPdf("main.pdf");
    expect(bytes).toBeInstanceOf(Uint8Array);
    expect(new TextDecoder().decode(bytes.subarray(0, 5))).toBe("%PDF-");
  });

  it("rejects a PDF reply that is not a PDF", async () => {
    const { invoke } = fakeInvoke(() => new TextEncoder().encode("<html>").buffer);
    expect((await rejection(createTauriPlatform(invoke, "off").readPdf("main.pdf"))).code).toBe("unexpectedReply");
  });

  it("rejects replies of the wrong kind or shape", async () => {
    const wrongKind = fakeInvoke(() => ({ kind: "text", data: { path: "x", text: "" } }));
    expect((await rejection(createTauriPlatform(wrongKind.invoke, "off").openWorkspace())).code).toBe("unexpectedReply");

    const jsonForPdf = fakeInvoke(() => ({ kind: "ack" }));
    expect((await rejection(createTauriPlatform(jsonForPdf.invoke, "off").readPdf("main.pdf"))).code).toBe("unexpectedReply");

    const notAnObject = fakeInvoke(() => "workspace");
    expect((await rejection(createTauriPlatform(notAnObject.invoke, "off").openWorkspace())).code).toBe("unexpectedReply");
  });

  it("turns core errors into typed platform errors", async () => {
    const invoke: Invoke = () => Promise.reject({ code: "pathRejected", message: "../x resolves outside the allowed folder" });
    const error = await rejection(createTauriPlatform(invoke, "off").readText("../x"));
    expect(error.code).toBe("pathRejected");
    expect(error.message).toContain("outside the allowed folder");
  });

  it("treats anything else that fails as a transport error", async () => {
    const invoke: Invoke = () => Promise.reject("command core_call not found");
    expect((await rejection(createTauriPlatform(invoke, "off").openWorkspace())).code).toBe("transport");

    const unknownCode: Invoke = () => Promise.reject({ code: "somethingNew", message: "?" });
    expect((await rejection(createTauriPlatform(unknownCode, "off").openWorkspace())).code).toBe("transport");
  });

  it("reports diagnostics only when the session allows it", async () => {
    const { invoke, calls } = fakeInvoke(() => ({ kind: "ack" }));
    await expect(createTauriPlatform(invoke, "measure").reportDiagnostics("ready", { "startup.readyMs": 1 })).resolves.toBeUndefined();
    expect(calls[0]).toEqual([
      "core_call",
      { request: { command: "diagnostics.report", args: { event: "ready", metrics: { "startup.readyMs": 1 } } } },
    ]);

    const spy = vi.fn<Invoke>();
    const error = await rejection(createTauriPlatform(spy, "off").reportDiagnostics("ready", {}));
    expect(error.code).toBe("forbidden");
    expect(spy).not.toHaveBeenCalled();
  });

  it("saves text with the path and the full contents", async () => {
    const { invoke, calls } = fakeInvoke(() => ({ kind: "ack" }));
    await expect(createTauriPlatform(invoke, "off").writeText("main.tex", "\\section{A}")).resolves.toBeUndefined();
    expect(calls[0]).toEqual([
      "core_call",
      { request: { command: "file.writeText", args: { path: "main.tex", text: "\\section{A}" } } },
    ]);
  });

  it("answers QA commands only in QA mode", async () => {
    const reply = { id: 3, state: null, error: { code: "notFound" as const, message: "x.tex does not exist" } };
    const { invoke, calls } = fakeInvoke(() => ({ kind: "ack" }));
    await expect(createTauriPlatform(invoke, "off", true).qaReply(reply)).resolves.toBeUndefined();
    expect(calls[0]).toEqual(["core_call", { request: { command: "qa.reply", args: reply } }]);

    const spy = vi.fn<Invoke>();
    const error = await rejection(createTauriPlatform(spy, "off").qaReply(reply));
    expect(error.code).toBe("forbidden");
    expect(spy).not.toHaveBeenCalled();
  });
});
