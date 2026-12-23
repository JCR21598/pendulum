import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { PlatformError } from "../platform/platform";
import { versionOf } from "../test/fakePlatform";
import { Documents } from "./documents";

const docs = (files: Record<string, string>) => {
  const documents = new Documents();
  for (const [path, text] of Object.entries(files)) documents.open(path, EditorState.create({ doc: text }), versionOf(text));
  return documents;
};

/** Replace the whole text of `path`, as an edit in the editor would. */
const edit = (documents: Documents, path: string, text: string) => {
  const state = documents.state(path);
  documents.update(path, state.update({ changes: { from: 0, to: state.doc.length, insert: text } }).state);
};

/** A write that waits until the test lets it finish (or fail). */
function deferredWrites() {
  const calls: Array<{ path: string; text: string; version: string; finish(): void; fail(error: Error): void }> = [];
  const write = (path: string, text: string, version: string) =>
    new Promise<string>((resolve, reject) =>
      calls.push({ path, text, version, finish: () => resolve(versionOf(text)), fail: reject }),
    );
  return { calls, write };
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("Documents", () => {
  it("saves the text as it was when the save started, so later edits stay unsaved", async () => {
    const documents = docs({ "a.tex": "one" });
    edit(documents, "a.tex", "two");
    const { calls, write } = deferredWrites();
    const saved = documents.save("a.tex", write);
    await tick();
    edit(documents, "a.tex", "three"); // typed while the write is in flight
    calls[0]!.finish();
    await saved;
    expect(calls[0]!.text).toBe("two");
    expect(documents.isDirty("a.tex")).toBe(true);
    edit(documents, "a.tex", "two");
    expect(documents.isDirty("a.tex")).toBe(false);
  });

  it("takes in text written by something else as saved, keeping the cursor and undo history", () => {
    const documents = docs({ "a.tex": "one two" });
    documents.update("a.tex", documents.state("a.tex").update({ selection: { anchor: 5 } }).state);
    documents.reload("a.tex", "one\r\nthree", versionOf("one\r\nthree"));
    expect(documents.state("a.tex").doc.toString()).toBe("one\nthree");
    expect(documents.state("a.tex").selection.main.head).toBe(5);
    expect(documents.isDirty("a.tex")).toBe(false);
    edit(documents, "a.tex", "one two");
    expect(documents.isDirty("a.tex")).toBe(true);
    // Unsaved changes are never dropped.
    expect(documents.reload("a.tex", "four", versionOf("four"))).toBe(false);
    expect(documents.state("a.tex").doc.toString()).toBe("one two");
  });

  it("leaves the rest of the text alone when part of it changes on disk", () => {
    const documents = docs({ "a.tex": "one\ntwo\nthree\nfour" });
    const before = documents.state("a.tex").update({ selection: { anchor: 9, head: 12 } }).state; // "hre"
    documents.update("a.tex", before);
    documents.reload("a.tex", "zero\none\ntwo\nthree\n4", "v2");
    const { from, to } = documents.state("a.tex").selection.main;
    expect(documents.state("a.tex").sliceDoc(from, to)).toBe("hre");
    const step = documents.step("a.tex")!;
    expect(step.startState).toBe(before);
    expect(step.state).toBe(documents.state("a.tex"));
    let changes = 0;
    step.changes.iterChanges(() => changes++);
    expect(changes).toBe(2);
    edit(documents, "a.tex", "typed");
    expect(documents.step("a.tex")).toBeNull();
  });

  describe("check", () => {
    const onDisk = (text: string) => async () => ({ text, version: versionOf(text) });

    it("takes a new text into a file without unsaved changes, and says whether it was news", async () => {
      const documents = docs({ "a.tex": "one" });
      expect(await documents.check("a.tex", onDisk("one"))).toBe(false);
      expect(await documents.check("a.tex", onDisk("two"))).toBe(true);
      expect(documents.state("a.tex").doc.toString()).toBe("two");
      expect(documents.isDirty("a.tex")).toBe(false);
      expect(await documents.check("a.tex", onDisk("two"))).toBe(false);
    });

    it("keeps unsaved changes, and forgets the conflict once the file is as it was or as the edits are", async () => {
      const documents = docs({ "a.tex": "one" });
      edit(documents, "a.tex", "mine");
      await documents.check("a.tex", onDisk("theirs"));
      expect(documents.state("a.tex").doc.toString()).toBe("mine");
      expect(documents.files().conflicts).toEqual(new Map([["a.tex", "changed"]]));
      await documents.check("a.tex", onDisk("one"));
      expect(documents.files().conflicts.size).toBe(0);
      expect(documents.isDirty("a.tex")).toBe(true);
      await documents.check("a.tex", onDisk("theirs"));
      await documents.check("a.tex", onDisk("mine"));
      expect(documents.files()).toEqual({ paths: ["a.tex"], dirty: new Set(), conflicts: new Map() });
    });

    it("keeps the text of a file that is gone, until it is back", async () => {
      const documents = docs({ "a.tex": "one" });
      expect(await documents.check("a.tex", async () => "missing")).toBe(true);
      expect(await documents.check("a.tex", async () => "missing")).toBe(false);
      expect(documents.state("a.tex").doc.toString()).toBe("one");
      expect(documents.files().conflicts).toEqual(new Map([["a.tex", "missing"]]));
      await documents.check("a.tex", onDisk("back"));
      expect(documents.files().conflicts.size).toBe(0);
      expect(documents.state("a.tex").doc.toString()).toBe("back");
    });

    it("waits for saves, so the file it finds is never one from before them", async () => {
      const documents = docs({ "a.tex": "one" });
      edit(documents, "a.tex", "two");
      const { calls, write } = deferredWrites();
      const saved = documents.save("a.tex", write);
      let disk = "one";
      const checked = documents.check("a.tex", () => onDisk(disk)());
      await tick();
      disk = "two";
      calls[0]!.finish();
      await saved;
      expect(await checked).toBe(false);
      expect(documents.files().conflicts.size).toBe(0);
      expect(documents.isDirty("a.tex")).toBe(false);
    });

    it("looks where the file is by then, drops what it finds once it is closed, and passes failures on", async () => {
      const documents = docs({ "a.tex": "one", "b.tex": "one" });
      const asked: string[] = [];
      const check = documents.check("a.tex", async (path) => {
        asked.push(path);
        return onDisk("two")();
      });
      documents.rename("a.tex", "c.tex", (state) => state);
      expect(await check).toBe(true);
      expect(asked).toEqual(["c.tex"]);
      expect(documents.state("c.tex").doc.toString()).toBe("two");
      const late = documents.check("b.tex", onDisk("two"));
      documents.close("b.tex");
      expect(await late).toBe(false);
      await expect(documents.check("c.tex", () => Promise.reject(new Error("offline")))).rejects.toThrow("offline");
      expect(documents.files().conflicts.size).toBe(0);
      expect(await documents.check("c.tex", onDisk("three"))).toBe(true);
    });
  });

  it("keeps the buffer and its unsaved state when a write fails", async () => {
    const documents = docs({ "a.tex": "one" });
    edit(documents, "a.tex", "two");
    const failed = documents.save("a.tex", () => Promise.reject(new Error("permission denied")));
    await expect(failed).rejects.toThrow("permission denied");
    expect(documents.state("a.tex").doc.toString()).toBe("two");
    expect(documents.isDirty("a.tex")).toBe(true);
  });

  it("writes one save at a time per file, in order, each with the latest text", async () => {
    const documents = docs({ "a.tex": "one" });
    const { calls, write } = deferredWrites();
    edit(documents, "a.tex", "two");
    const first = documents.save("a.tex", write);
    await tick(); // the first write has started
    edit(documents, "a.tex", "three");
    const second = documents.save("a.tex", write);
    await tick();
    expect(calls).toHaveLength(1); // the second waits for the first
    calls[0]!.fail(new Error("disk full"));
    await expect(first).rejects.toThrow("disk full");
    await tick();
    expect(calls.map((c) => c.text)).toEqual(["two", "three"]);
    calls[1]!.finish();
    await second;
    expect(documents.isDirty("a.tex")).toBe(false);
  });

  it("writes to where the file is when its turn comes, and records the save after a rename", async () => {
    const documents = docs({ "a.tex": "one" });
    edit(documents, "a.tex", "two");
    const { calls, write } = deferredWrites();
    const blocker = documents.save("a.tex", write);
    const queued = documents.save("a.tex", write);
    await tick();
    edit(documents, "a.tex", "three");
    documents.rename("a.tex", "b.tex", (state) => state);
    calls[0]!.finish();
    await blocker;
    await tick();
    expect(calls[1]!.path).toBe("b.tex");
    calls[1]!.finish();
    await queued;
    expect(documents.isDirty("b.tex")).toBe(false);
  });

  it("skips a queued save for a file closed before its turn", async () => {
    const documents = docs({ "a.tex": "one" });
    edit(documents, "a.tex", "two");
    const { calls, write } = deferredWrites();
    const first = documents.save("a.tex", write);
    const second = documents.save("a.tex", write);
    await tick();
    edit(documents, "a.tex", "three");
    documents.close("a.tex");
    calls[0]!.finish();
    await expect(first).resolves.toBe(true);
    await expect(second).resolves.toBe(false);
    expect(calls).toHaveLength(1);
  });

  it("keeps tab order through renames", () => {
    const documents = docs({ "a.tex": "", "ch/b.tex": "", "c.tex": "" });
    documents.rename("ch", "chapters", (state) => state);
    expect(documents.paths()).toEqual(["a.tex", "chapters/b.tex", "c.tex"]);
  });

  it("notifies listeners only when what they show changes, not on every edit", async () => {
    const documents = docs({ "a.tex": "one", "b.tex": "" });
    let heard = 0;
    const stop = documents.subscribe(() => heard++);
    const heardAfter = (work: () => void) => {
      const before = heard;
      work();
      return heard - before;
    };
    const clean = documents.files();
    expect(heardAfter(() => edit(documents, "a.tex", "two"))).toBe(1);
    expect(documents.files()).toEqual({ paths: ["a.tex", "b.tex"], dirty: new Set(["a.tex"]), conflicts: new Map() });
    expect(documents.files()).not.toBe(clean);
    const dirty = documents.files();
    for (const text of ["three", "four", "five"]) expect(heardAfter(() => edit(documents, "a.tex", text))).toBe(0);
    expect(documents.files()).toBe(dirty);
    expect(heardAfter(() => edit(documents, "a.tex", "one"))).toBe(1); // back to what is on disk
    edit(documents, "a.tex", "six");
    const before = heard;
    await documents.save("a.tex", async (_path, text) => versionOf(text));
    expect(heard - before).toBe(1);
    expect(documents.files().dirty.size).toBe(0);
    // The editor doesn't show these yet, so it has to hear.
    expect(heardAfter(() => documents.reload("a.tex", "seven", versionOf("seven")))).toBe(1);
    expect(heardAfter(() => documents.rename("a.tex", "c.tex", (state) => state))).toBe(1);
    expect(heardAfter(() => documents.close("c.tex"))).toBe(1);
    stop();
    expect(heardAfter(() => documents.close("b.tex"))).toBe(0);
  });

  it("knows about saves under way, those of closed files and failed ones included", async () => {
    const documents = docs({ "a.tex": "one", "b.tex": "one" });
    expect(documents.settling()).toBeNull();
    const { calls, write } = deferredWrites();
    edit(documents, "a.tex", "two");
    edit(documents, "b.tex", "two");
    const a = documents.save("a.tex", write);
    const b = documents.save("b.tex", write);
    await tick();
    documents.close("a.tex");
    let settled = false;
    const all = documents.settling()!.then(() => void (settled = true));
    calls[1]!.fail(new Error("disk full"));
    await expect(b).rejects.toThrow("disk full");
    await tick();
    expect(settled).toBe(false);
    calls[0]!.finish();
    await a;
    await all;
    expect(documents.settling()).toBeNull();
  });

  it("writes nothing when an earlier save already wrote the text", async () => {
    const documents = docs({ "a.tex": "one" });
    edit(documents, "a.tex", "two");
    const { calls, write } = deferredWrites();
    const first = documents.save("a.tex", write);
    const second = documents.save("a.tex", write);
    await tick();
    calls[0]!.finish();
    await expect(Promise.all([first, second])).resolves.toEqual([true, true]);
    expect(calls).toHaveLength(1);
  });

  it("saves over the version it last read or wrote, and marks a file that isn't that any more", async () => {
    const documents = docs({ "a.tex": "one" });
    const versions: string[] = [];
    const save = () =>
      documents.save("a.tex", async (_path, text, version) => {
        versions.push(version);
        return versionOf(text);
      });
    edit(documents, "a.tex", "two");
    await save();
    edit(documents, "a.tex", "three");
    await save();
    expect(versions).toEqual([versionOf("one"), versionOf("two")]);

    edit(documents, "a.tex", "mine");
    const stale = () => Promise.reject(new PlatformError("changedOnDisk", "changed"));
    await expect(documents.save("a.tex", stale)).rejects.toThrow("changed");
    expect(documents.files().conflicts).toEqual(new Map([["a.tex", "changed"]]));
    expect(documents.state("a.tex").doc.toString()).toBe("mine");
    const gone = () => Promise.reject(new PlatformError("notFound", "gone"));
    await expect(documents.save("a.tex", gone)).rejects.toThrow("gone");
    expect(documents.files().conflicts).toEqual(new Map([["a.tex", "missing"]]));

    // Keeping mine replaces the version the user saw, no other.
    documents.keepMine("a.tex", "theirs", versionOf("theirs"));
    expect(documents.files()).toEqual({ paths: ["a.tex"], dirty: new Set(["a.tex"]), conflicts: new Map() });
    await save();
    expect(versions.at(-1)).toBe(versionOf("theirs"));
    // Taking theirs shows it, and undo could still bring mine back.
    edit(documents, "a.tex", "mine again");
    documents.takeDisk("a.tex", "theirs", versionOf("theirs"));
    expect(documents.state("a.tex").doc.toString()).toBe("theirs");
    expect(documents.isDirty("a.tex")).toBe(false);
  });

  describe("moving and removing files while saves are queued", () => {
    const setup = async () => {
      const documents = docs({ "ch/a.tex": "one", "b.tex": "one" });
      const { calls, write } = deferredWrites();
      edit(documents, "ch/a.tex", "two");
      const underWay = documents.save("ch/a.tex", write);
      await tick();
      edit(documents, "ch/a.tex", "three");
      const steps: string[] = [];
      let finishMove = () => {};
      const change = (then: () => void) =>
        documents.exclusive("ch", async () => {
          steps.push("started");
          await new Promise<void>((resolve) => (finishMove = resolve));
          then();
        });
      return { documents, calls, write, underWay, steps, change, finish: () => finishMove() };
    };

    it("moves a file only between saves, and saves queued meanwhile go to its new path", async () => {
      const { documents, calls, write, underWay, steps, change, finish } = await setup();
      const moved = change(() => documents.rename("ch", "parts", (state) => state));
      const queued = documents.save("ch/a.tex", write);
      await tick();
      expect(steps).toEqual([]); // the write under way comes first
      calls[0]!.finish();
      await underWay;
      await tick();
      expect(steps).toEqual(["started"]);
      expect(calls).toHaveLength(1); // the queued save waits for the move
      finish();
      await moved;
      await tick();
      expect(calls[1]).toMatchObject({ path: "parts/a.tex", text: "three", version: versionOf("two") });
      calls[1]!.finish();
      await expect(queued).resolves.toBe(true);
    });

    it("never writes a removed file, and carries on when the removal fails", async () => {
      const { documents, calls, write, change, finish } = await setup();
      calls[0]!.finish();
      const failed = documents.exclusive("ch", () => Promise.reject(new Error("no Trash")));
      const after = documents.save("ch/a.tex", write);
      await expect(failed).rejects.toThrow("no Trash");
      await tick();
      calls[1]!.finish();
      await after;
      expect(documents.isDirty("ch/a.tex")).toBe(false);

      edit(documents, "ch/a.tex", "four");
      const removed = change(() => void documents.close("ch"));
      const queued = documents.save("ch/a.tex", write);
      await tick();
      finish();
      await removed;
      await expect(queued).resolves.toBe(false);
      expect(calls).toHaveLength(2);
    });

    it("leaves files elsewhere alone", async () => {
      const { documents, calls, write, change } = await setup();
      void change(() => {});
      edit(documents, "b.tex", "two");
      void documents.save("b.tex", write);
      await tick();
      expect(calls.at(-1)!.path).toBe("b.tex");
    });
  });
});
