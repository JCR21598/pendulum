import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import type { Request, Response, SessionEvent } from "./bindings";
import { PlatformError } from "./platform";
import { sampleTex, sampleWorkspace } from "../test/fakePlatform";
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

    await expect(platform.project(7).readText("main.tex")).resolves.toEqual({ path: "main.tex", text: "\\documentclass{article}" });
    expect(calls[0]).toEqual(["core_call", { session: 7, request: { command: "file.readText", args: { path: "main.tex" } } }]);
  });

  it("returns PDF bytes from a raw binary reply", async () => {
    const { invoke } = fakeInvoke(() => pdfBytes.buffer.slice(0));
    const bytes = await createTauriPlatform(invoke, "off").project(7).readPdf("main.pdf");
    expect(bytes).toBeInstanceOf(Uint8Array);
    expect(new TextDecoder().decode(bytes.subarray(0, 5))).toBe("%PDF-");
  });

  it("rejects a PDF reply that is not a PDF", async () => {
    const { invoke } = fakeInvoke(() => new TextEncoder().encode("<html>").buffer);
    expect((await rejection(createTauriPlatform(invoke, "off").project(7).readPdf("main.pdf"))).code).toBe("unexpectedReply");
  });

  it("rejects replies of the wrong kind or shape", async () => {
    const wrongKind = fakeInvoke(() => ({ kind: "text", data: { path: "x", text: "" } }));
    expect((await rejection(createTauriPlatform(wrongKind.invoke, "off").openWorkspace())).code).toBe("unexpectedReply");

    const jsonForPdf = fakeInvoke(() => ({ kind: "ack" }));
    expect((await rejection(createTauriPlatform(jsonForPdf.invoke, "off").project(7).readPdf("main.pdf"))).code).toBe("unexpectedReply");

    const notAnObject = fakeInvoke(() => "workspace");
    expect((await rejection(createTauriPlatform(notAnObject.invoke, "off").openWorkspace())).code).toBe("unexpectedReply");
  });

  it("turns core errors into typed platform errors", async () => {
    const invoke: Invoke = () => Promise.reject({ code: "pathRejected", message: "../x resolves outside the allowed folder" });
    const error = await rejection(createTauriPlatform(invoke, "off").project(7).readText("../x"));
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

  it("saves text with the path, the full contents and the version it replaces", async () => {
    const { invoke, calls } = fakeInvoke(() => ({ kind: "written", data: { path: "main.tex", version: "v2" } }));
    await expect(createTauriPlatform(invoke, "off").project(7).writeText("main.tex", "\\section{A}", "v1")).resolves.toBe("v2");
    expect(calls[0]).toEqual([
      "core_call",
      { session: 7, request: { command: "file.writeText", args: { path: "main.tex", text: "\\section{A}", version: "v1" } } },
    ]);
  });

  it("manages Pendulum's own TeX Live without a session", async () => {
    const found = [{ name: "units", summary: "Units", files: ["units.sty"], downloadBytes: 9 }];
    const { invoke, calls } = fakeInvoke((request) =>
      request.command === "tex.findPackages" ? { kind: "texPackages", data: found } : { kind: "managedTex", data: sampleTex() },
    );
    const platform = createTauriPlatform(invoke, "off");
    await expect(platform.readTex()).resolves.toEqual(sampleTex());
    await platform.installTex();
    await expect(platform.findTexPackages(["units.sty"])).resolves.toEqual(found);
    await platform.addTexPackages(["units"]);
    await platform.cancelTex();
    await platform.removeTex();
    expect(calls.map(([, args]) => args)).toEqual([
      { request: { command: "tex.status" } },
      { request: { command: "tex.install" } },
      { request: { command: "tex.findPackages", args: { files: ["units.sty"] } } },
      { request: { command: "tex.addPackages", args: { packages: ["units"] } } },
      { request: { command: "tex.cancel" } },
      { request: { command: "tex.remove" } },
    ]);
  });

  it("keeps, lists and recovers unsaved text", async () => {
    const id = "0".repeat(32);
    const found = {
      edits: [{ id, path: "a.tex", savedAt: 1, disk: "missing" as const, diskVersion: null, diskSavedAt: null }],
      stranded: [{ id: "stage/b.tex", name: "b.tex", path: "b.tex", kind: "file" as const }],
    };
    const { invoke, calls } = fakeInvoke((request): Response => {
      switch (request.command) {
        case "recovery.list":
          return { kind: "recovery", data: found };
        case "recovery.read":
          return { kind: "text", data: { path: "a.tex", text: "A", version: "v1" } };
        case "file.writeCopy":
          return { kind: "written", data: { path: "a-recovered.tex", version: "v2" } };
        case "entry.putBack":
          return { kind: "written", data: { path: "b.tex", version: null } };
        default:
          return { kind: "ack" };
      }
    });
    const platform = createTauriPlatform(invoke, "off");
    const project = platform.project(7);
    const entry = { id, path: "a.tex", text: "A", version: "v1" };
    await expect(project.listRecovery()).resolves.toEqual(found);
    await expect(project.readRecovery(id)).resolves.toMatchObject({ path: "a.tex", text: "A" });
    await expect(project.writeCopy("a.tex", "A")).resolves.toEqual({ path: "a-recovered.tex", version: "v2" });
    await expect(project.putBack("stage/b.tex")).resolves.toBe("b.tex");
    await project.writeRecovery(entry);
    await platform.discardRecovery(id);
    // Discarding names the entry by its id alone: it may be about a project that was just left.
    expect(calls.map(([, args]) => (args as { session?: number }).session)).toEqual([7, 7, 7, 7, 7, undefined]);
    expect(calls.map(([, args]) => (args as { request: Request }).request)).toEqual([
      { command: "recovery.list" },
      { command: "recovery.read", args: { id } },
      { command: "file.writeCopy", args: { path: "a.tex", text: "A" } },
      { command: "entry.putBack", args: { id: "stage/b.tex" } },
      { command: "recovery.write", args: entry },
      { command: "recovery.discard", args: { id } },
    ]);
  });

  it("starts and stops builds, and reads what they made", async () => {
    const pdf = new TextEncoder().encode("%PDF-1.7");
    const { invoke, calls } = fakeInvoke((request) => {
      if (request.command === "build.readPdf") return pdf;
      return request.command === "build.readLog" ? { kind: "buildLog", data: { log: 4, text: "log", next: 3 } } : { kind: "ack" };
    });
    const project = createTauriPlatform(invoke, "off").project(7);
    await project.startBuild(5, "automatic");
    await project.cancelBuild(5);
    await expect(project.readBuiltPdf(2)).resolves.toEqual(pdf);
    await expect(project.readBuildLog(4, 9)).resolves.toEqual({ log: 4, text: "log", next: 3 });
    expect(calls.map(([, args]) => args)).toEqual([
      { session: 7, request: { command: "build.start", args: { task: 5, trigger: "automatic" } } },
      { session: 7, request: { command: "build.cancel", args: { task: 5 } } },
      { session: 7, request: { command: "build.readPdf", args: { build: 2 } } },
      { session: 7, request: { command: "build.readLog", args: { log: 4, offset: 9 } } },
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

  it("sends the project and structure commands with their arguments", async () => {
    const workspace = { kind: "workspace", data: sampleWorkspace() } satisfies Response;
    const { invoke, calls } = fakeInvoke(() => workspace);
    const platform = createTauriPlatform(invoke, "off");
    const project = platform.project(7);
    await project.readInfo();
    await project.createFile("chapters/new.tex");
    await project.createFolder("chapters/figures");
    await project.moveEntry("a.tex", "chapters/a.tex");
    await project.trashEntry("old");
    await platform.openRecentProject("/projects/paper");
    await project.updateSettings({ mainFile: "thesis.tex", engine: null, bibliography: null });
    expect(calls.map(([, args]) => (args as { session?: number }).session)).toEqual([7, 7, 7, 7, 7, undefined, 7]);
    expect(calls.map(([, args]) => (args as { request: Request }).request)).toEqual([
      { command: "workspace.open" },
      { command: "file.create", args: { path: "chapters/new.tex" } },
      { command: "folder.create", args: { path: "chapters/figures" } },
      { command: "entry.move", args: { from: "a.tex", to: "chapters/a.tex" } },
      { command: "entry.trash", args: { path: "old" } },
      { command: "project.openRecent", args: { path: "/projects/paper" } },
      { command: "project.updateSettings", args: { mainFile: "thesis.tex", engine: null, bibliography: null } },
    ]);
  });

  it("lists folders and recent projects", async () => {
    const listing = { path: "", entries: [{ name: "main.tex", path: "main.tex", kind: "file" as const }], truncated: false };
    const recent = [{ path: "/p", name: "p", available: true }];
    const { invoke } = fakeInvoke((request) =>
      request.command === "folder.list" ? { kind: "folder", data: listing } : { kind: "recentProjects", data: recent },
    );
    const platform = createTauriPlatform(invoke, "off");
    await expect(platform.project(7).listFolder("")).resolves.toEqual(listing);
    await expect(platform.recentProjects()).resolves.toEqual(recent);
    await expect(platform.forgetRecentProject("/p")).resolves.toEqual(recent);
  });

  it("reports a cancelled folder picker as null", async () => {
    const { invoke } = fakeInvoke(() => ({ kind: "cancelled" }));
    await expect(createTauriPlatform(invoke, "off").chooseProject()).resolves.toBeNull();
    const chosen = fakeInvoke(() => ({ kind: "workspace", data: sampleWorkspace() }));
    await expect(createTauriPlatform(chosen.invoke, "off").chooseProject()).resolves.toEqual(sampleWorkspace());
  });

  it("passes the new error codes through", async () => {
    for (const code of ["alreadyExists", "permissionDenied", "invalidName", "changedOnDisk"] as const) {
      const invoke: Invoke = async () => {
        throw { code, message: "x" };
      };
      expect((await rejection(createTauriPlatform(invoke, "off").project(7).createFile("x"))).code).toBe(code);
    }
  });

  it("hears about close requests once the host knows it listens, and closes only when told to", async () => {
    const { invoke, calls } = fakeInvoke(() => ({ kind: "ack" }));
    const platform = createTauriPlatform(invoke, "off");
    const steps = () => calls.map(([, args]) => (args as { request: Request }).request);
    const handler = vi.fn();
    const stop = platform.onCloseRequested(handler);
    expect(steps()).toEqual([{ command: "app.close", args: { step: "ready" } }]);
    window.dispatchEvent(new Event("pendulum:close-requested"));
    expect(handler).toHaveBeenCalledTimes(1);
    expect(steps()[1]).toEqual({ command: "app.close", args: { step: "received" } });
    await platform.confirmClose();
    expect(steps()[2]).toEqual({ command: "app.close", args: { step: "confirm" } });
    stop();
    window.dispatchEvent(new Event("pendulum:close-requested"));
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("starts a toolchain check under the number its events will carry", async () => {
    const { invoke, calls } = fakeInvoke(() => ({ kind: "ack" }));
    await expect(createTauriPlatform(invoke, "off").project(7).detectToolchain(3)).resolves.toBeUndefined();
    expect(calls).toEqual([["core_call", { session: 7, request: { command: "toolchain.detect", args: { task: 3 } } }]]);
  });

  describe("events", () => {
    const { invoke } = fakeInvoke(() => ({ kind: "ack" }));
    const send = (detail: unknown) => window.dispatchEvent(new CustomEvent("pendulum:session-event", { detail }));
    const event = (session: number): SessionEvent => ({
      session,
      task: 1,
      event: { kind: "toolchain.progress", data: { checked: 1, total: 7 } },
    });

    it("go only to the session they are about, until it stops listening", () => {
      const platform = createTauriPlatform(invoke, "off");
      const [first, second] = [vi.fn(), vi.fn()];
      const stop = platform.project(1).onEvent(first);
      const stopSecond = platform.project(2).onEvent(second);
      send(event(1));
      send(event(3));
      expect(first.mock.calls).toEqual([[event(1)]]);
      expect(second).not.toHaveBeenCalled();
      stop();
      send(event(1));
      send(event(2));
      expect(first).toHaveBeenCalledTimes(1);
      expect(second.mock.calls).toEqual([[event(2)]]);
      stopSecond();
    });

    it("of every kind in the contract are known, and anything else is reported and dropped", () => {
      const schema = JSON.parse(readFileSync("crates/pendulum-core/schema/contract.schema.json", "utf8")) as {
        $defs: { ProjectEvent: { oneOf: { properties: { kind: { const: string } } }[] } };
      };
      const kinds = schema.$defs.ProjectEvent.oneOf.map((variant) => variant.properties.kind.const);
      expect(kinds).toContain("toolchain.failed");
      const error = vi.spyOn(console, "error").mockImplementation(() => {});
      const handler = vi.fn();
      const stop = createTauriPlatform(invoke, "off").project(1).onEvent(handler);
      for (const kind of kinds) send({ session: 1, task: 1, event: { kind, data: {} } });
      expect(handler).toHaveBeenCalledTimes(kinds.length);
      expect(error).not.toHaveBeenCalled();

      const bad = [null, "x", {}, { session: 1, task: 1 }, { session: "1", task: 1, event: event(1).event }];
      for (const detail of [...bad, { session: 1, task: 1, event: { kind: "somethingNew" } }]) send(detail);
      expect(handler).toHaveBeenCalledTimes(kinds.length);
      expect(error).toHaveBeenCalledTimes(bad.length + 1);
      stop();
      error.mockRestore();
    });
  });
});
