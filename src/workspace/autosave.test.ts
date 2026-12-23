import { EditorState } from "@codemirror/state";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RecoveryWrite } from "../platform";
import { versionOf } from "../test/fakePlatform";
import { Autosave, type AutosaveWork } from "./autosave";
import { Documents } from "./documents";

const TIMINGS = { saveMs: 1000, keepMs: 300 };

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);

/** Open files with autosave on, a "disk", and the recovery entries as a restarted app would find them. */
function setup(files: Record<string, string> = { "a.tex": "one" }) {
  const documents = new Documents();
  for (const [path, text] of Object.entries(files)) documents.open(path, EditorState.create({ doc: text }), versionOf(text));
  const disk = new Map(Object.entries(files));
  const journal = new Map<string, RecoveryWrite>();
  /** Every write to the project, in order. */
  const writes: Array<[string, string]> = [];
  /** When set, the next writes wait for it. */
  let gate: Promise<void> | null = null;
  const save = vi.fn((path: string) =>
    documents
      .save(path, async (at, text) => {
        writes.push([at, text]);
        await gate;
        disk.set(at, text);
        return versionOf(text);
      })
      .catch(() => {}),
  );
  const work: AutosaveWork = {
    save,
    keep: vi.fn(async (entry) => void journal.set(entry.id, entry)),
    drop: vi.fn(async (id) => void journal.delete(id)),
    keepFailed: vi.fn(),
  };
  const autosave = new Autosave(documents, work, TIMINGS);
  const stop = autosave.start();
  const edit = (path: string, text: string) => {
    const state = documents.state(path);
    documents.update(path, state.update({ changes: { from: 0, to: state.doc.length, insert: text } }).state);
  };
  /** Hold writes until the returned function is called. */
  const holdWrites = () => {
    let release = () => {};
    gate = new Promise((resolve) => (release = resolve));
    return () => {
      gate = null;
      release();
    };
  };
  const kept = () => Object.fromEntries([...journal.values()].map(({ path, text }) => [path, text]));
  return { documents, disk, journal, writes, work, autosave, stop, edit, holdWrites, kept };
}

describe("Autosave", () => {
  it("writes once per burst of edits, when it pauses", async () => {
    const { edit, writes, documents } = setup();
    for (let i = 1; i <= 20; i++) {
      edit("a.tex", "x".repeat(i));
      await pass(200); // four seconds of typing in all
    }
    expect(writes).toEqual([]);
    await pass(799);
    expect(writes).toEqual([]);
    await pass(1);
    expect(writes).toEqual([["a.tex", "x".repeat(20)]]);
    expect(documents.isDirty("a.tex")).toBe(false);
    await pass(60_000);
    expect(writes).toHaveLength(1);

    edit("a.tex", "second burst");
    await pass(1000);
    expect(writes).toHaveLength(2);
  });

  it("writes edits made during a save once more, after it", async () => {
    const { edit, writes, disk, documents, holdWrites, kept } = setup();
    edit("a.tex", "two");
    const release = holdWrites();
    await pass(1000);
    expect(writes).toEqual([["a.tex", "two"]]);
    for (const text of ["thr", "thre", "three"]) {
      edit("a.tex", text);
      await pass(100);
    }
    await pass(5000); // the second save is due, but waits for the first
    expect(writes).toHaveLength(1);
    expect(kept()).toEqual({ "a.tex": "three" });
    release();
    await pass(0);
    expect(writes).toEqual([
      ["a.tex", "two"],
      ["a.tex", "three"],
    ]);
    await pass(10_000);
    expect(writes).toHaveLength(2);
    expect(disk.get("a.tex")).toBe("three");
    expect(documents.isDirty("a.tex")).toBe(false);
    expect(kept()).toEqual({});
  });

  it("adds no write when the user saves first, or undoes the edit", async () => {
    const { edit, writes, work } = setup();
    edit("a.tex", "two");
    await pass(100);
    await work.save("a.tex");
    await pass(10_000);
    expect(writes).toHaveLength(1);
    edit("a.tex", "three");
    edit("a.tex", "two");
    await pass(10_000);
    expect(writes).toHaveLength(1);
  });

  it("saves each file on its own time", async () => {
    const { edit, writes } = setup({ "a.tex": "", "b.tex": "" });
    edit("a.tex", "a");
    await pass(600);
    edit("b.tex", "b");
    await pass(400);
    expect(writes).toEqual([["a.tex", "a"]]);
    await pass(600);
    expect(writes).toEqual([
      ["a.tex", "a"],
      ["b.tex", "b"],
    ]);
  });

  it("keeps unsaved text while typing goes on, and drops it once it is saved", async () => {
    const { edit, kept, work, documents, journal } = setup();
    for (let i = 1; i <= 10; i++) {
      edit("a.tex", "x".repeat(i));
      await pass(100);
    }
    expect(kept()["a.tex"]!.length).toBeGreaterThanOrEqual(7);
    expect(work.save).not.toHaveBeenCalled();
    // The entry says which version the text was edited from.
    expect(journal.get(documents.id("a.tex"))!.version).toBe(versionOf("one"));
    await pass(1000);
    expect(kept()).toEqual({});
  });

  it("leaves a file in conflict with the disk to the user, and keeps its text", async () => {
    const { documents, edit, writes, kept } = setup();
    edit("a.tex", "mine");
    documents.reload("a.tex", "theirs", versionOf("theirs"));
    await pass(1000);
    edit("a.tex", "mine too");
    await pass(10_000);
    expect(writes).toEqual([]);
    expect(kept()).toEqual({ "a.tex": "mine too" });
    documents.takeDisk("a.tex", "theirs", versionOf("theirs"));
    await pass(1000);
    expect(kept()).toEqual({});
  });

  it("saves again once the disk is back to what the edits were made to", async () => {
    const { documents, edit, writes } = setup();
    edit("a.tex", "mine");
    documents.reload("a.tex", "theirs", versionOf("theirs"));
    await pass(1000);
    documents.reload("a.tex", "one", versionOf("one"));
    await pass(1000);
    expect(writes).toEqual([["a.tex", "mine"]]);
  });

  it("keeps the text when a save fails", async () => {
    const { edit, kept, work, documents } = setup();
    vi.mocked(work.save).mockImplementation((path) =>
      documents.save(path, () => Promise.reject(new Error("disk full"))).catch(() => {}),
    );
    edit("a.tex", "two");
    await pass(60_000);
    expect(work.save).toHaveBeenCalledTimes(1); // not over and over
    expect(kept()).toEqual({ "a.tex": "two" });
    edit("a.tex", "three"); // the next burst tries again
    await pass(1000);
    expect(work.save).toHaveBeenCalledTimes(2);
    expect(kept()).toEqual({ "a.tex": "three" });
  });

  it("says once when text can't be kept, holds on to the last entry, and tries again", async () => {
    const { edit, kept, work, journal, autosave } = setup();
    autosave.hold("saves");
    edit("a.tex", "two");
    await pass(300);
    const keep = vi.mocked(work.keep).getMockImplementation()!;
    vi.mocked(work.keep).mockRejectedValue(new Error("disk full"));
    edit("a.tex", "three");
    await pass(300);
    edit("a.tex", "four");
    await pass(25_000);
    expect(work.keepFailed).toHaveBeenCalledTimes(1);
    expect(kept()).toEqual({ "a.tex": "two" });
    vi.mocked(work.keep).mockImplementation(keep);
    await pass(10_000);
    expect(kept()).toEqual({ "a.tex": "four" });
    expect(journal.size).toBe(1);
  });

  it("saves nothing while on hold, then what is due", async () => {
    const { edit, writes, autosave, kept, work } = setup();
    autosave.hold("saves");
    edit("a.tex", "two");
    await pass(5000);
    expect(writes).toEqual([]);
    expect(kept()).toEqual({ "a.tex": "two" });
    autosave.hold("none");
    await pass(1000);
    expect(writes).toEqual([["a.tex", "two"]]);

    autosave.hold("all"); // another project may be open in the core by now
    edit("a.tex", "three");
    await pass(5000);
    expect(work.keep).toHaveBeenCalledTimes(1);
  });

  it("follows a rename, for the save and for the entry", async () => {
    const { documents, edit, writes, kept, journal } = setup({ "ch/a.tex": "one" });
    edit("ch/a.tex", "two");
    await pass(400);
    expect(kept()).toEqual({ "ch/a.tex": "two" });
    documents.rename("ch", "parts", (state) => state);
    await pass(300);
    expect(kept()).toEqual({ "parts/a.tex": "two" });
    expect(journal.size).toBe(1);
    await pass(300);
    expect(writes).toEqual([["parts/a.tex", "two"]]);
  });

  it("drops the entry of a file closed unsaved, unless told to leave it, and no other", async () => {
    const { documents, edit, kept, autosave, writes } = setup({ "a.tex": "", "b.tex": "", "c.tex": "" });
    autosave.hold("saves");
    for (const path of ["a.tex", "b.tex", "c.tex"]) edit(path, path);
    await pass(300);
    documents.close("a.tex");
    await pass(0);
    expect(kept()).toEqual({ "b.tex": "b.tex", "c.tex": "c.tex" });
    edit("b.tex", "newer");
    await expect(autosave.keepNow("b.tex")).resolves.toBe(true);
    autosave.leave("b.tex");
    documents.close("b.tex");
    autosave.hold("none");
    await pass(10_000);
    expect(kept()).toEqual({ "b.tex": "newer" });
    expect(writes).toEqual([["c.tex", "c.tex"]]);
  });

  it("drops an entry whose file closes while it is being written", async () => {
    const { documents, edit, kept, work, journal, autosave } = setup();
    let written = () => {};
    vi.mocked(work.keep).mockImplementation(async (entry) => {
      await new Promise<void>((resolve) => (written = resolve));
      journal.set(entry.id, entry);
    });
    edit("a.tex", "two");
    await pass(300);
    documents.close("a.tex");
    let settled = false;
    void autosave.settling()!.then(() => (settled = true));
    await pass(0);
    expect(settled).toBe(false);
    written();
    await pass(0);
    expect(settled).toBe(true);
    expect(kept()).toEqual({});
    expect(autosave.settling()).toBeNull();
  });

  it("drops everything when the changes are given up, and nothing when it just stops", async () => {
    const { edit, kept, autosave, stop, writes } = setup({ "a.tex": "", "b.tex": "" });
    edit("a.tex", "a");
    edit("b.tex", "b");
    await pass(400);
    autosave.hold("all");
    await autosave.dropAll();
    await pass(10_000);
    expect(kept()).toEqual({});
    autosave.hold("saves"); // not given up after all
    await pass(400);
    expect(kept()).toEqual({ "a.tex": "a", "b.tex": "b" });
    stop();
    await pass(10_000);
    expect(kept()).toEqual({ "a.tex": "a", "b.tex": "b" });
    expect(writes).toEqual([]);
  });

  it("is done once it has dropped an entry, however often it hears the file is saved", async () => {
    const { documents, edit, kept, autosave } = setup();
    edit("a.tex", "two");
    await pass(400);
    expect(kept()).toEqual({ "a.tex": "two" });
    const find = documents.find.bind(documents);
    let looks = 0;
    documents.find = (id) => {
      if (++looks > 100) throw new Error("it looks for ever"); // which nothing else would interrupt
      return find(id);
    };
    documents.reload("a.tex", "two", versionOf("two"));
    documents.replace("a.tex", documents.state("a.tex"));
    documents.replace("a.tex", documents.state("a.tex"));
    await pass(400);
    expect(kept()).toEqual({});
    expect(autosave.settling()).toBeNull();
    edit("a.tex", "three");
    await pass(400);
    expect(kept()).toEqual({ "a.tex": "three" });
  });

  it("starts nothing more once it is stopped, also when it was keeping text just then", async () => {
    const { edit, work, autosave, stop } = setup();
    let finish = () => {};
    vi.mocked(work.keep).mockImplementation(() => new Promise<void>((resolve) => (finish = resolve)));
    edit("a.tex", "two");
    const kept = autosave.keepNow("a.tex");
    stop();
    finish();
    expect(await kept).toBe(false);
    await pass(10_000);
    expect(work.keep).toHaveBeenCalledOnce();
    expect(work.save).not.toHaveBeenCalled();
  });
});
