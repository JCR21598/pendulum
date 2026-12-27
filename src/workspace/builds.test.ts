import { EditorState } from "@codemirror/state";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BuildReport } from "../platform";
import { sampleBuild } from "../test/fakePlatform";
import { type BuildResult, Builds, type BuildWork, explain } from "./builds";
import { Documents } from "./documents";

const IDLE = 1000;

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

const pass = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

/** A project with two open files, whose builds end when the test says so. */
function setup({ automatic = false } = {}) {
  const documents = new Documents();
  for (const path of ["a.tex", "b.tex"]) documents.open(path, EditorState.create({ doc: "one" }), "v1");
  /** Every build the core was asked for: what it is of, and who asked. */
  const started: { task: number; trigger: string; texts: string }[] = [];
  const text = () => documents.paths().map((path) => documents.state(path).doc.toString()).join("|");
  const work = {
    save: vi.fn<BuildWork["save"]>(async () => null),
    start: vi.fn<BuildWork["start"]>(async (task, trigger) => void started.push({ task, trigger, texts: text() })),
    cancel: vi.fn<BuildWork["cancel"]>(async () => {}),
    finished: vi.fn<BuildWork["finished"]>(),
  };
  const builds = new Builds();
  const options = { automatic: false, idleMs: IDLE, settings: "pdflatex" };
  builds.configure(options);
  const stop = builds.start(documents, work);
  if (automatic) builds.configure({ ...options, automatic });
  const edit = (path: string, insert: string) => {
    const state = documents.state(path);
    documents.update(path, state.update({ changes: { from: 0, to: state.doc.length, insert } }).state);
  };
  /** The core says that a build, the latest unless told which, has ended. */
  const finish = async (report: Partial<BuildReport> = {}, { task } = started.at(-1)!) => {
    builds.heard({ session: 1, task, event: { kind: "build.finished", data: sampleBuild(report) } });
    await pass();
  };
  return { documents, builds, options, work, started, stop, edit, finish };
}

/** What a promise resolved to by now. */
async function settled<T>(promise: Promise<T>): Promise<T | "pending"> {
  await pass();
  return Promise.race([promise, Promise.resolve("pending" as const)]);
}

describe("the last report", () => {
  it("is outdated once something changed since its build began, until the next one ends", async () => {
    const { builds, edit, finish, started } = setup();
    void builds.compile();
    await pass();
    builds.heard({ session: 1, task: started[0]!.task, event: { kind: "build.started", data: { mainFile: "a.tex" } } });
    expect(builds.state()).toMatchObject({ mainFile: "a.tex", report: null, outdated: false });
    await finish({ outcome: "failed", built: null, message: "first" });
    const { reportedAt } = builds.state();
    expect(builds.state()).toMatchObject({ mainFile: null, outdated: false, reportedAt: Date.now() });

    edit("a.tex", "two");
    expect(builds.state()).toMatchObject({ status: "failed", outdated: true });
    void builds.compile();
    await pass(10);
    edit("a.tex", "three"); // too late for this build
    expect(builds.state()).toMatchObject({ report: { message: "first" }, reportedAt, outdated: true });
    await finish({ message: "second" });
    expect(builds.state()).toMatchObject({ report: { message: "second" }, outdated: true });
    void builds.compile();
    await pass();
    await finish();
    expect(builds.state().outdated).toBe(false);
  });

  it("stays when a later build is cancelled", async () => {
    const { builds, finish } = setup();
    void builds.compile();
    await pass();
    await finish({ outcome: "failed", built: null, message: "first" });
    void builds.compile();
    await pass();
    builds.cancel();
    expect(builds.state()).toMatchObject({ status: "cancelled", report: { message: "first" }, message: null });
  });
});

describe("Compile", () => {
  it("saves, builds, and tells how it went", async () => {
    const { builds, work, started, finish } = setup();
    let saved!: (problem: string | null) => void;
    work.save.mockReturnValueOnce(new Promise((resolve) => (saved = resolve)));
    const result = builds.compile();
    await pass();
    expect(builds.state().status).toBe("saving");
    expect(started).toEqual([]); // not before everything is on disk

    saved(null);
    await pass();
    expect(builds.state().status).toBe("building");
    expect(started).toMatchObject([{ trigger: "manual" }]);
    await finish();
    expect(await result).toMatchObject({ outcome: "succeeded", report: { built: { build: 1 } } });
    expect(builds.state()).toMatchObject({ status: "succeeded", message: null });
    expect(work.finished).toHaveBeenCalledTimes(1);
  });

  it("isn't mistaken for a build from before the page was loaded again", async () => {
    const tasks = [];
    for (let load = 0; load < 2; load++) {
      vi.resetModules();
      const page = await import("./builds");
      const start = vi.fn<BuildWork["start"]>(async () => {});
      const builds = new page.Builds();
      builds.configure({ automatic: false, idleMs: IDLE, settings: "pdflatex" });
      builds.start(new Documents(), { save: async () => null, start, cancel: async () => {}, finished() {} });
      void builds.compile();
      await pass();
      tasks.push(start.mock.lastCall![0]);
    }
    expect(tasks[0]).not.toBe(tasks[1]);
    for (const task of tasks) expect(task).toBeLessThan(2 ** 32); // what the core counts with
  });

  it("doesn't build when a file can't be saved, and says why", async () => {
    const { builds, work, started } = setup();
    work.save.mockResolvedValueOnce("a.tex couldn't be saved");
    expect(await builds.compile()).toEqual({ outcome: "notRun", message: "a.tex couldn't be saved" });
    expect(builds.state()).toMatchObject({ status: "notRun", message: "a.tex couldn't be saved" });
    expect(started).toEqual([]);
  });

  it("says why the core didn't build", async () => {
    const { builds, work, started } = setup();
    work.start.mockRejectedValueOnce(new Error("no main file"));
    expect(await builds.compile()).toEqual({ outcome: "notRun", message: "no main file" });

    const result = builds.compile();
    await pass();
    const error = { code: "processFailed" as const, message: "latexmk isn't installed" };
    builds.heard({ session: 1, task: started[0]!.task, event: { kind: "build.failed", data: error } });
    expect(await result).toEqual({ outcome: "notRun", message: "latexmk isn't installed" });
  });

  it("tells failures and timeouts apart, and keeps the first error until the next build", async () => {
    const { builds, finish } = setup();
    const error = { severity: "error" as const, message: "Undefined control sequence.", file: "a.tex", line: 3 };
    let result = builds.compile();
    await pass();
    await finish({ outcome: "failed", built: null, diagnostics: [error] });
    expect((await result).outcome).toBe("failed");
    expect(builds.state().message).toBe("a.tex, line 3: Undefined control sequence.");

    result = builds.compile();
    expect(builds.state().message).toBeNull();
    await pass();
    await finish({ outcome: "timedOut", built: null, message: "It took longer than 5 minutes." });
    expect((await result).outcome).toBe("timedOut");
    expect(builds.state()).toMatchObject({ status: "timedOut", message: "It took longer than 5 minutes." });
    builds.dismiss();
    expect(builds.state()).toMatchObject({ status: "timedOut", message: null });
  });

  it("starts over when something changed since, and never shows the older result", async () => {
    const { builds, work, started, edit, finish } = setup();
    const first = builds.compile();
    await pass();
    edit("a.tex", "two");
    const second = builds.compile();
    expect(await first).toEqual({ outcome: "superseded" });
    await pass();
    expect(work.cancel).toHaveBeenCalledTimes(1);
    expect(started.map(({ texts }) => texts)).toEqual(["one|one", "two|one"]);

    await finish({ built: { build: 7 } }, started[0]!); // too late
    expect(work.finished).not.toHaveBeenCalled();
    expect(await settled(second)).toBe("pending");
    await finish({ built: { build: 8 } });
    expect(await second).toMatchObject({ report: { built: { build: 8 } } });
  });

  it("goes on with the same build when nothing changed", async () => {
    const { builds, started, finish } = setup();
    const first = builds.compile();
    await pass();
    const second = builds.compile();
    await finish();
    expect(await second).toBe(await first);
    expect(started).toHaveLength(1);
  });

  it("stops the older build also when the newer one can't run", async () => {
    const { builds, work, edit } = setup();
    void builds.compile();
    await pass();
    edit("a.tex", "two");
    work.save.mockResolvedValueOnce("no");
    expect((await builds.compile()).outcome).toBe("notRun");
    expect(work.cancel).toHaveBeenCalledTimes(1);
  });

  it("can be cancelled, also while saving", async () => {
    const { builds, work, started, finish } = setup();
    let result: Promise<BuildResult> = builds.compile();
    builds.cancel();
    expect(await result).toEqual({ outcome: "cancelled" });
    await pass();
    expect(started).toEqual([]);

    result = builds.compile();
    await pass();
    builds.cancel();
    expect(await result).toEqual({ outcome: "cancelled" });
    expect(work.cancel).toHaveBeenCalledTimes(1);
    await finish(); // it ended just before that
    expect(builds.state().status).toBe("cancelled");
    expect(work.finished).not.toHaveBeenCalled();
  });

  it("is cancelled only once the core has taken in that it started", async () => {
    const { builds, work, started } = setup();
    const told: string[] = [];
    const taken: (() => void)[] = [];
    work.start.mockImplementation((task, trigger) => {
      told.push(`start ${task}`);
      started.push({ task, trigger, texts: "" });
      return new Promise((resolve) => taken.push(resolve));
    });
    work.cancel.mockImplementation(async (task) => void told.push(`cancel ${task}`));
    const first = builds.compile();
    await pass();
    builds.cancel();
    expect(await first).toEqual({ outcome: "cancelled" });
    const second = builds.compile();
    await pass();
    const { task } = started[0]!;
    expect(told).toEqual([`start ${task}`]);
    taken[0]!();
    await pass();
    expect(told).toEqual([`start ${task}`, `cancel ${task}`, `start ${task + 1}`]);

    // One that is cancelled before its turn comes never starts.
    builds.cancel();
    void builds.compile();
    await pass();
    builds.cancel();
    taken[1]!();
    await pass();
    expect(await second).toEqual({ outcome: "cancelled" });
    expect(told.filter((call) => call.startsWith("start"))).toHaveLength(2);
  });

  it("starts over with other settings", async () => {
    const { builds, options, started, work } = setup();
    const first = builds.compile();
    await pass();
    builds.configure({ ...options, settings: "xelatex" });
    expect(await first).toEqual({ outcome: "superseded" });
    await pass();
    expect(started.map(({ trigger }) => trigger)).toEqual(["manual", "manual"]);
    expect(work.cancel).toHaveBeenCalledTimes(1);
  });

  it("doesn't start over for settings it saved itself", async () => {
    const { builds, options, work, started } = setup();
    work.save.mockImplementationOnce(async () => {
      builds.configure({ ...options, settings: "xelatex" });
      return null;
    });
    void builds.compile();
    await pass();
    expect(started).toHaveLength(1);
    void builds.compile();
    await pass();
    expect(started).toHaveLength(1);
  });
});

describe("automatic builds", () => {
  it("never run unless they are on", async () => {
    const { builds, started, edit } = setup();
    edit("a.tex", "two");
    builds.changed(["figure.png"]);
    await pass(60_000);
    expect(started).toEqual([]);
  });

  it("run once when a project opens", async () => {
    const { started, finish } = setup({ automatic: true });
    await pass();
    expect(started).toMatchObject([{ trigger: "automatic" }]);
    await finish();
    await pass(60_000);
    expect(started).toHaveLength(1);
  });

  it("build a burst of edits to several files once, when it is over", async () => {
    const { builds, started, edit, finish } = setup({ automatic: true });
    await pass();
    await finish();
    for (let i = 0; i < 5; i++) {
      edit("a.tex", `a${i}`);
      edit("b.tex", `b${i}`);
      builds.changed(["figure.png"]);
      await pass(IDLE - 1);
    }
    expect(started).toHaveLength(1);
    await pass(1);
    expect(started.slice(1)).toMatchObject([{ trigger: "automatic", texts: "a4|b4" }]);
  });

  it("let the build under way finish, then build what changed meanwhile once", async () => {
    const { builds, work, started, edit, finish } = setup({ automatic: true });
    await pass();
    for (const text of ["two", "three", "four"]) {
      edit("a.tex", text);
      await pass(IDLE * 3);
    }
    expect(started).toHaveLength(1);
    expect(work.cancel).not.toHaveBeenCalled();
    expect(builds.state()).toMatchObject({ status: "building", again: true });
    await finish({ built: { build: 1 } });
    expect(work.finished).toHaveBeenCalledTimes(1); // it shows what it made until the next one is done
    expect(started.map(({ texts }) => texts)).toEqual(["one|one", "four|one"]);
    await finish({ built: { build: 2 } });
    await pass(60_000);
    expect(started).toHaveLength(2);
  });

  it("wait until typing pauses, also when the build before that has finished", async () => {
    const { started, edit, finish } = setup({ automatic: true });
    await pass();
    edit("a.tex", "tw");
    await finish();
    await pass(IDLE - 1);
    edit("a.tex", "two");
    await pass(IDLE - 1);
    expect(started).toHaveLength(1);
    await pass(1);
    expect(started).toHaveLength(2);
  });

  it("wait for the last of several edits, also when an earlier pause came during a build", async () => {
    const { started, edit, finish } = setup({ automatic: true });
    await pass();
    edit("a.tex", "two");
    await pass(IDLE); // due, but the first build is still under way
    edit("a.tex", "three");
    await pass(IDLE / 2);
    await finish();
    expect(started).toHaveLength(1);
    await pass(IDLE / 2);
    expect(started.map(({ texts }) => texts)).toEqual(["one|one", "three|one"]);
  });

  it("leave nothing over for later once Compile is pressed", async () => {
    const { builds, started, edit, finish } = setup({ automatic: true });
    await pass();
    await finish();
    edit("a.tex", "two");
    void builds.compile();
    await pass(IDLE * 2);
    await finish();
    await pass(IDLE * 2);
    expect(started.map(({ trigger }) => trigger)).toEqual(["automatic", "manual"]);
  });

  it("don't come back after Cancel until something changes", async () => {
    const { builds, started, edit } = setup({ automatic: true });
    await pass();
    edit("a.tex", "two");
    await pass(IDLE);
    builds.cancel();
    await pass(60_000);
    expect(started).toHaveLength(1);
    edit("a.tex", "three");
    await pass(IDLE);
    expect(started).toHaveLength(2);
  });

  it("wait while they are on hold", async () => {
    const { builds, started, edit, finish } = setup({ automatic: true });
    await pass();
    await finish();
    builds.hold(true);
    edit("a.tex", "two");
    await pass(IDLE * 5);
    expect(started).toHaveLength(1);
    builds.hold(false);
    await pass();
    expect(started).toHaveLength(2);
  });

  it("stop, with the one under way, when the project is no longer trusted", async () => {
    const { builds, options, work, started, edit } = setup({ automatic: true });
    await pass();
    edit("a.tex", "two");
    builds.configure({ ...options, automatic: false, settings: "not trusted" });
    expect(builds.state().status).toBe("cancelled");
    await pass();
    expect(work.cancel).toHaveBeenCalledTimes(1);
    await pass(60_000);
    expect(started).toHaveLength(1);
  });

  it("start over at once with other settings", async () => {
    const { builds, options, started, finish } = setup({ automatic: true });
    await pass();
    builds.configure({ ...options, automatic: true, settings: "xelatex" });
    await pass();
    expect(started).toHaveLength(2);
    await finish();
    await pass(60_000);
    expect(started).toHaveLength(2);
  });

  it("aren't set off by files that builds make, or by saving", async () => {
    const { documents, builds, started, edit, finish } = setup({ automatic: true });
    await pass();
    await finish();
    builds.changed(["main.aux", "main.synctex.gz", "out/main.log"]);
    builds.changed([]);
    await pass(IDLE);
    expect(started).toHaveLength(1);
    edit("a.tex", "two");
    await pass(IDLE);
    await finish();
    await documents.save("a.tex", async () => "v2");
    await pass(IDLE);
    expect(started).toHaveLength(2);
  });

  it("are tried again once a file that was in conflict can be saved", async () => {
    const { documents, work, started, edit, finish } = setup({ automatic: true });
    await pass();
    await finish();
    edit("a.tex", "mine");
    documents.lost("a.tex", "changed");
    work.save.mockResolvedValueOnce("a.tex is in conflict");
    await pass(IDLE);
    expect(started).toHaveLength(1);
    documents.keepMine("a.tex", "theirs", "v2");
    await pass(IDLE);
    expect(started).toHaveLength(2);
  });

  it("end with the project", async () => {
    const { builds, started, stop, edit } = setup({ automatic: true });
    await pass();
    edit("a.tex", "two");
    stop();
    await pass(60_000);
    expect(started).toHaveLength(1);
    expect((await builds.compile()).outcome).toBe("notRun");
  });
});

describe("explain", () => {
  it("prefers the build's own message, then says where the first error is", () => {
    const at = (file: string | null, line: number | null) =>
      explain(sampleBuild({ diagnostics: [{ severity: "warning", message: "w", file, line }, { severity: "error", message: "e", file, line }] }));
    expect(at("a.tex", 2)).toBe("a.tex, line 2: e");
    expect(at("a.tex", null)).toBe("a.tex: e");
    expect(at(null, null)).toBe("e");
    expect(explain(sampleBuild({ message: "It took too long." }))).toBe("It took too long.");
  });
});
