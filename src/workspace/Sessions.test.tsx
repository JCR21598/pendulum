// Switching projects with work still under way, through the real adapter: whatever arrives late from
// a project that was left changes nothing in the one that is open, even when it is the same folder.
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ProjectEvent, QaUiCommand } from "../platform/bindings";
import { PlatformProvider } from "../platform/context";
import { createTauriPlatform } from "../platform/tauri";
import { FakeCore } from "../test/fakeCore";
import { sampleToolchain } from "../test/fakePlatform";
import { contextMenu, editor, item, typeInEditor } from "../test/workspace";
import { Autosave } from "./autosave";
import { Workspace } from "./Workspace";

vi.mock("./pdf/viewer", () => ({}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const detected = (overrides = {}): ProjectEvent => ({ kind: "toolchain.detected", data: sampleToolchain([], overrides) });
const PROBLEM = { issues: [{ severity: "error" as const, setting: null, program: null, message: "Something is missing." }] };
const FAILURE: ProjectEvent = { kind: "toolchain.failed", data: { code: "io", message: "crashed" } };
const progress = (checked: number): ProjectEvent => ({ kind: "toolchain.progress", data: { checked, total: 7 } });

const badge = () => screen.getByRole("button", { name: /LaTeX|TeX Live/ }).textContent;
const title = () => screen.getByRole("heading", { level: 1 }).textContent;

async function start() {
  const a: Record<string, string> = { "main.tex": "In A", "notes.tex": "Notes of A" };
  const b: Record<string, string> = { "main.tex": "In B" };
  const core = new FakeCore({ A: a, B: b }, "A");
  const view = render(
    <PlatformProvider platform={createTauriPlatform(core.invoke, "off", true)}>
      <Workspace />
    </PlatformProvider>,
  );
  await editor("main.tex");
  await waitFor(() => expect(core.checks).toHaveLength(1));
  return { core, view, a, b };
}

/** Open `name` with the folder picker, and wait until it is loaded and its toolchain is being checked. */
async function openProject(core: FakeCore, name: string) {
  const checks = core.checks.length;
  core.pick = name;
  await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
  await waitFor(() => {
    expect(title()).toBe(name);
    expect(screen.getByRole("main").getAttribute("aria-busy")).toBe("false");
    expect(core.checks).toHaveLength(checks + 1);
  });
}

/** Ways back to project A, in a new session. */
const routes = [
  { route: "A → B → A", stops: ["B", "A"] },
  { route: "A opened again", stops: ["A"] },
];

describe.each(routes)("late arrivals, $route", ({ stops }) => {
  it("takes background results only from the session that is open", async () => {
    const { core } = await start();
    const old = core.checks[0]!;
    for (const stop of stops) await openProject(core, stop);
    expect(core.checks.at(-1)!.session).not.toBe(old.session);

    // Also under the number of the check now under way: the session alone tells them apart.
    for (const from of [old, { ...core.checks.at(-1)!, session: old.session }]) {
      for (const late of [progress(3), detected(PROBLEM), FAILURE]) {
        act(() => core.send(late, from));
        expect(badge()).toBe("Checking for LaTeX…");
      }
    }
    act(() => core.send(detected()));
    expect(badge()).toBe("TeX Live 2026");
    for (const late of [progress(3), detected(PROBLEM), FAILURE]) {
      act(() => core.send(late, old));
      expect(badge()).toBe("TeX Live 2026");
    }
  });

  it("shows nothing of a file that finishes opening, or fails to, after the switch", async () => {
    const { core, a } = await start();
    core.hold = (request) => request.command === "file.readText" && request.args.path === "notes.tex";
    for (const works of [true, false]) {
      const row = await item("notes.tex");
      if (!works) delete a["notes.tex"];
      await userEvent.click(row);
      await waitFor(() => expect(core.held).toHaveLength(1));
      for (const stop of stops) await openProject(core, stop);
      await act(async () => core.held.shift()!.release());
      expect(screen.queryByRole("textbox", { name: "Source: notes.tex" })).toBeNull();
      expect((await editor("main.tex")).textContent).toBe("In A");
      expect(screen.queryByRole("alert")).toBeNull();
    }
  });

  it("says nothing about a change that worked, or failed, in the session before", async () => {
    const { core } = await start();
    for (const name of ["new.tex", "main.tex"]) {
      core.hold = (request) => request.command === "file.create";
      await userEvent.click(screen.getByRole("button", { name: /new file/i }));
      const input = within(await screen.findByRole("dialog")).getByRole("textbox");
      await userEvent.clear(input);
      await userEvent.type(input, `${name}{Enter}`);
      await waitFor(() => expect(core.held).toHaveLength(1));
      await userEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));
      for (const stop of stops) await openProject(core, stop);
      await act(async () => core.held.shift()!.release());
      expect(screen.queryByText(/Created|already exists/)).toBeNull();
      expect(screen.queryByRole("textbox", { name: "Source: new.tex" })).toBeNull();
      expect(await editor("main.tex")).toBeTruthy();
    }
  });
});

/** Send the page a QA command, as the host does. */
const command = (id: number, command: QaUiCommand) =>
  act(async () => {
    (window.__PENDULUM_QA_QUEUE__ ??= []).push([id, command]);
    window.__PENDULUM_QA_DRAIN__!();
  });

/** Switch to B as QA mode does: the core first, without waiting for what is under way in A. */
async function switchNow(core: FakeCore) {
  core.open("B");
  await command(99, { command: "reload" });
  await waitFor(() => expect(title()).toBe("B"));
  expect((await editor("main.tex")).textContent).toBe("In B");
}

describe("work under way for a project that is left", () => {
  const steps = {
    async rename() {
      await contextMenu("main.tex", /rename/i);
      const input = within(await screen.findByRole("dialog")).getByRole("textbox");
      await userEvent.clear(input);
      await userEvent.type(input, "other.tex{Enter}");
    },
    async trash(name = "main.tex") {
      await contextMenu(name, /trash/i);
      await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: /trash/i }));
    },
  };

  it.each(["rename", "trash"] as const)("doesn't %s the next project's file of the same name", async (step) => {
    const { core, b } = await start();
    await typeInEditor("main.tex", "New ");
    core.hold = (request) => request.command === "file.writeText";
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(core.held).toHaveLength(1));
    await steps[step](); // waits for that save
    await switchNow(core);
    core.hold = () => false;
    await act(async () => core.held.shift()!.release());
    await act(async () => {}); // whatever comes after it
    expect(b).toEqual({ "main.tex": "In B" });
    expect(core.kept).toEqual([]);
    expect(screen.queryByText(/Moved|Renamed/)).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("leaves the next project's recovery alone when a file with newer changes was on its way to the Trash", async () => {
    const { core } = await start();
    const keepNow = vi.spyOn(Autosave.prototype, "keepNow");
    await userEvent.click(await item("notes.tex"));
    await typeInEditor("notes.tex", "New ");
    core.hold = (request) => request.command === "file.writeText";
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(core.held).toHaveLength(1));
    await typeInEditor("notes.tex", "Newer ");
    await steps.trash("notes.tex");
    await switchNow(core);
    await act(async () => core.held.shift()!.release());
    await act(async () => {});
    expect(keepNow).not.toHaveBeenCalled();
    expect(core.kept).toEqual([]);
  });

  it("closes its dialog, with what was chosen there", async () => {
    const { core } = await start();
    const choose = async () => {
      await userEvent.click(screen.getByRole("button", { name: "Checking for LaTeX…" }));
      return within(screen.getByRole("dialog", { name: "Compile Settings" })).getByRole("combobox", { name: /engine/i });
    };
    const engine = await choose();
    const before = engine.textContent;
    await userEvent.click(engine);
    await userEvent.click(await screen.findByRole("option", { name: /lualatex/i }));
    expect(engine.textContent).not.toBe(before);
    await openProject(core, "B");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect((await choose()).textContent).toBe(before);
  });

  it("opens no dialog about it while another project is being chosen", async () => {
    const { core } = await start();
    core.pick = "B";
    core.hold = (request) => request.command === "project.choose";
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    await waitFor(() => expect(core.held).toHaveLength(1));
    await userEvent.click(screen.getByRole("button", { name: "Checking for LaTeX…" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await act(async () => core.held.shift()!.release());
    await waitFor(() => expect(title()).toBe("B"));
  });

  it.each<QaUiCommand>([
    { command: "edit", args: { path: "notes.tex", line: 1, text: "Late" } },
    { command: "save", args: { path: "notes.tex" } },
  ])("stops a QA $command", async (late) => {
    const { core, b } = await start();
    core.hold = (request) => request.command === "file.readText" && request.args.path === "notes.tex";
    await command(1, late);
    expect(core.held).toHaveLength(1);
    await switchNow(core);
    await act(async () => core.held.shift()!.release());
    await waitFor(() => expect(core.answers.find((a) => a.id === 1)?.error?.code).toBe("sessionEnded"));
    expect((await editor("main.tex")).textContent).toBe("In B");
    expect(b).toEqual({ "main.tex": "In B" });
  });
});

describe("a session's own background work", () => {
  it("shows how far the first check is, and takes no result from a check that was replaced", async () => {
    const { core } = await start();
    await userEvent.click(screen.getByRole("button", { name: "Checking for LaTeX…" }));
    const dialog = screen.getByRole("dialog", { name: "Compile Settings" });
    act(() => core.send(progress(3)));
    expect(within(dialog).getByText(/3 of 7 programs checked/)).toBeTruthy();
    act(() => core.send(detected()));

    await userEvent.click(within(dialog).getByRole("button", { name: "Check Again" }));
    const [first, second] = core.checks;
    expect(second).toMatchObject({ session: first!.session });
    act(() => core.send(detected(PROBLEM), first));
    expect(within(dialog).queryByText("Something is missing.")).toBeNull();
    expect(within(dialog).getByRole("status").textContent).toBe("Checking the TeX installation…");
    act(() => core.send(detected(PROBLEM), second));
    expect(within(dialog).getByText("Something is missing.")).toBeTruthy();
    expect(within(dialog).getByRole("status").textContent).toBe("");
  });

  it("reports a check that failed", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const { core } = await start();
    act(() => core.send(FAILURE));
    expect(badge()).toBe("LaTeX check failed");
    expect(error).toHaveBeenCalledTimes(1);
  });

  it("takes changes on disk only from the watch of the session that is open", async () => {
    const { core, a, b } = await start();
    const old = core.watches[0]!;
    await openProject(core, "B");
    const changed: ProjectEvent = { kind: "files.changed", data: { paths: ["main.tex"], all: false, shared: false } };
    a["main.tex"] = b["main.tex"] = "Changed";
    act(() => core.send(changed, old));
    act(() => core.send(changed, { ...core.watches.at(-1)!, session: old.session }));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect((await editor("main.tex")).textContent).toBe("In B");
    act(() => core.send(changed, core.watches.at(-1)!));
    await waitFor(async () => expect((await editor("main.tex")).textContent).toBe("Changed"));
  });

  it("keeps the same listeners however often projects are opened, and none once the window closes", async () => {
    const listeners = new Map<string, number>();
    const count = (type: string, by: number) => listeners.set(type, (listeners.get(type) ?? 0) + by);
    const { addEventListener: add, removeEventListener: remove } = window;
    vi.spyOn(window, "addEventListener").mockImplementation((...args: Parameters<typeof add>) => {
      count(args[0], 1);
      add.apply(window, args);
    });
    vi.spyOn(window, "removeEventListener").mockImplementation((...args: Parameters<typeof remove>) => {
      count(args[0], -1);
      remove.apply(window, args);
    });
    const { core, view } = await start();
    const before = new Map(listeners);
    expect(before.get("pendulum:session-event")).toBe(3); // for the toolchain, the files and the builds
    for (const stop of ["B", "A", "A", "B", "A"]) await openProject(core, stop);
    for (const [type, n] of before) if (type.startsWith("pendulum:")) expect(listeners.get(type), type).toBe(n);
    view.unmount();
    expect(listeners.get("pendulum:session-event")).toBe(0);
    expect(listeners.get("pendulum:close-requested")).toBe(0);
  });
});
