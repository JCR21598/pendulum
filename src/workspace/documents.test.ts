import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";
import { Documents } from "./documents";

const docs = (files: Record<string, string>) => {
  const documents = new Documents();
  for (const [path, text] of Object.entries(files)) documents.open(path, EditorState.create({ doc: text }));
  return documents;
};

/** Replace the whole text of `path`, as an edit in the editor would. */
const edit = (documents: Documents, path: string, text: string) => {
  const state = documents.state(path);
  documents.update(path, state.update({ changes: { from: 0, to: state.doc.length, insert: text } }).state);
};

/** A write that waits until the test lets it finish (or fail). */
function deferredWrites() {
  const calls: Array<{ path: string; text: string; finish(): void; fail(error: Error): void }> = [];
  const write = (path: string, text: string) =>
    new Promise<void>((resolve, reject) => calls.push({ path, text, finish: resolve, fail: reject }));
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
    documents.reload("a.tex", "one\r\nthree");
    expect(documents.state("a.tex").doc.toString()).toBe("one\nthree");
    expect(documents.state("a.tex").selection.main.head).toBe(5);
    expect(documents.isDirty("a.tex")).toBe(false);
    edit(documents, "a.tex", "one two");
    expect(documents.isDirty("a.tex")).toBe(true);
    // Unsaved changes are never dropped.
    expect(documents.reload("a.tex", "four")).toBe(false);
    expect(documents.state("a.tex").doc.toString()).toBe("one two");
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
    expect(documents.files()).toEqual({ paths: ["a.tex", "b.tex"], dirty: new Set(["a.tex"]) });
    expect(documents.files()).not.toBe(clean);
    const dirty = documents.files();
    for (const text of ["three", "four", "five"]) expect(heardAfter(() => edit(documents, "a.tex", text))).toBe(0);
    expect(documents.files()).toBe(dirty);
    expect(heardAfter(() => edit(documents, "a.tex", "one"))).toBe(1); // back to what is on disk
    edit(documents, "a.tex", "six");
    const before = heard;
    await documents.save("a.tex", async () => {});
    expect(heard - before).toBe(1);
    expect(documents.files().dirty.size).toBe(0);
    // The editor doesn't show these yet, so it has to hear.
    expect(heardAfter(() => documents.reload("a.tex", "seven"))).toBe(1);
    expect(heardAfter(() => documents.rename("a.tex", "c.tex", (state) => state))).toBe(1);
    expect(heardAfter(() => documents.close("c.tex"))).toBe(1);
    stop();
    expect(heardAfter(() => documents.close("b.tex"))).toBe(0);
  });

  it("knows about saves under way, those of closed files and failed ones included", async () => {
    const documents = docs({ "a.tex": "one", "b.tex": "one" });
    expect(documents.settling()).toBeNull();
    const { calls, write } = deferredWrites();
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
});
