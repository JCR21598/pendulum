// Switching projects with work still under way, through the real adapter: whatever arrives late from
// a project that was left changes nothing in the one that is open, even when it is the same folder.
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ProjectEvent } from "../platform/bindings";
import { PlatformProvider } from "../platform/context";
import { createTauriPlatform } from "../platform/tauri";
import { FakeCore } from "../test/fakeCore";
import { sampleToolchain } from "../test/fakePlatform";
import { editor, item } from "../test/workspace";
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
  const core = new FakeCore({ A: a, B: { "main.tex": "In B" } }, "A");
  const view = render(
    <PlatformProvider platform={createTauriPlatform(core.invoke, "off")}>
      <Workspace />
    </PlatformProvider>,
  );
  await editor("main.tex");
  await waitFor(() => expect(core.checks).toHaveLength(1));
  return { core, view, a };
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

  it("keeps one listener however often projects are opened, and none once the window closes", async () => {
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
    expect(before.get("pendulum:session-event")).toBe(1);
    for (const stop of ["B", "A", "A", "B", "A"]) await openProject(core, stop);
    for (const [type, n] of before) if (type.startsWith("pendulum:")) expect(listeners.get(type), type).toBe(n);
    view.unmount();
    expect(listeners.get("pendulum:session-event")).toBe(0);
    expect(listeners.get("pendulum:close-requested")).toBe(0);
  });
});
