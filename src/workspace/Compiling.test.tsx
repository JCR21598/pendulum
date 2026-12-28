// Compiling through the whole workspace: what is saved, built and shown, and when it happens by itself.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type BuildReport, PlatformError, type WorkspaceInfo } from "../platform";
import { type FakePlatform, sampleBuild, sampleToolchain } from "../test/fakePlatform";
import { type FakeProject, fakeProject } from "../test/fakeProject";
import { editor, mod, modUp, openWorkspace, typeInEditor } from "../test/workspace";
import { loadPdf } from "./pdf/viewer";

vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
  PdfViewer: {
    create: vi.fn(async () => ({
      pageCount: 1,
      scale: 1,
      fitWidth: true,
      firstRender: Promise.resolve(5),
      onChange: vi.fn(() => () => {}),
      destroy: vi.fn(),
    })),
  },
}));

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const FILES = { "main.tex": "one\n", "chapter.tex": "chapter\n" };

/** A project whose builds are numbered, and make a PDF of what is on disk. */
function project(info: Partial<WorkspaceInfo> = {}, overrides: Partial<FakePlatform> = {}): FakeProject & { builds: string[] } {
  const builds: string[] = [];
  const p: FakeProject = fakeProject(FILES, {
    build: async () => {
      builds.push(p.entries.get("main.tex")!);
      return sampleBuild({ built: { build: builds.length } });
    },
    ...overrides,
  });
  const open = p.platform.openWorkspace;
  p.platform.openWorkspace = async () => ({ ...(await open()), ...info });
  p.platform.setBuildTrust = async (buildTrusted) => {
    info = { ...info, buildTrusted };
    return p.platform.openWorkspace();
  };
  return Object.assign(p, { builds });
}

const compile = () => screen.getByRole<HTMLButtonElement>("button", { name: "Compile" });
const status = (text: string | RegExp) => screen.findByText(text, { selector: ".build-status *" });
/** The PDF last opened in the preview. */
const shown = () => new TextDecoder().decode(vi.mocked(loadPdf).mock.lastCall![0]).split("\n")[0];
/** Long enough for anything that is going to happen to have happened. */
const settle = (ms = 60) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));

describe("Compile", () => {
  it("saves every open file, builds, and shows the new PDF", async () => {
    const p = await openWorkspace(project());
    await typeInEditor("main.tex", "two ");
    await userEvent.click(compile());
    await status("Compiled in 1.2 s");
    expect(p.builds).toEqual(["two one\n"]);
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 1"));

    // The shortcut does the same, from inside the editor too.
    (await editor("main.tex")).focus();
    await typeInEditor("main.tex", "three ");
    await userEvent.keyboard(`${mod}{Enter}${modUp}`);
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 2"));
    expect(p.builds).toEqual(["two one\n", "three two one\n"]);
  });

  it("builds nothing when a file can't be saved", async () => {
    const p = await openWorkspace(project());
    await typeInEditor("main.tex", "two ");
    p.readOnly.add("");
    await userEvent.click(compile());
    const alert = await screen.findByText(/Not compiled, because main\.tex couldn't be saved: .*permission denied/);
    expect(alert.closest("[role=alert]")).toBeTruthy();
    await status("Not compiled");
    expect(p.builds).toEqual([]);

    p.readOnly.clear();
    await userEvent.click(compile());
    await status(/Compiled in/);
    expect(screen.queryByText(/Not compiled/)).toBeNull();
  });

  it("builds nothing while a file is in conflict with the disk", async () => {
    const p = await openWorkspace(project());
    await typeInEditor("main.tex", "mine ");
    p.entries.set("main.tex", "theirs\n");
    act(() => p.platform.filesChanged({ paths: ["main.tex"] }));
    await screen.findByRole("alert", { name: "Files changed outside Pendulum" });
    await userEvent.click(compile());
    await screen.findByText(/something else changed main\.tex on disk\. Choose which version to keep/);
    expect(p.builds).toEqual([]);
  });

  it("keeps the last good PDF when a build fails, says what is wrong, and shows the whole log", async () => {
    const report: Partial<BuildReport> = {
      outcome: "failed",
      built: null,
      diagnostics: [{ severity: "error", message: "Undefined control sequence.", file: "chapter.tex", line: 4 }],
    };
    let log = 1;
    const readBuildLog = vi.fn(async (asked: number | null, offset: number) =>
      asked === log && offset > 0 ? { log, text: "the end", next: null } : { log, text: `first part of ${log}, `, next: 12 },
    );
    const p = await openWorkspace(project({}, { readBuildLog }));
    await userEvent.click(compile());
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 1"));
    p.platform.build = async () => sampleBuild(report);
    await userEvent.click(compile());
    await screen.findByRole("button", { name: "Error: Undefined control sequence. chapter.tex, line 4" });
    await status("Compile failed: 1 error");
    await settle();
    expect(shown()).toBe("%PDF-1.7 build 1");

    await userEvent.click(screen.getByRole("button", { name: "Show Log" }));
    const dialog = await screen.findByRole("dialog", { name: "Build Log" });
    await within(dialog).findByText("first part of 1,");
    log = 2; // compiled again meanwhile
    await userEvent.click(within(dialog).getByRole("button", { name: "Show More" }));
    await within(dialog).findByText("first part of 2,");
    await userEvent.click(within(dialog).getByRole("button", { name: "Show More" }));
    await within(dialog).findByText("first part of 2, the end");
    expect(within(dialog).queryByRole("button", { name: "Show More" })).toBeNull();
  });

  it("waits for a save under way, also of a file that was changed back since", async () => {
    const p = await openWorkspace(project());
    const write = p.platform.writeText;
    let written!: () => void;
    p.platform.writeText = async (...args) => {
      await new Promise<void>((resolve) => (written = resolve));
      return write(...args);
    };
    await typeInEditor("main.tex", "x");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(written).toBeDefined());
    (await editor("main.tex")).focus();
    await userEvent.keyboard("{Backspace}");
    p.platform.writeText = write;
    await userEvent.click(compile());
    await settle();
    expect(p.builds).toEqual([]);
    act(() => written());
    await status(/Compiled in/);
    expect(p.builds).toEqual(["one\n"]);
  });

  it("writes nothing to a project that opens while it waits for a save", async () => {
    const p = await openWorkspace(project());
    p.platform.chooseProject = () => p.platform.openWorkspace();
    const written: ((version: string) => void)[] = [];
    p.platform.writeText = vi.fn(() => new Promise<string>((resolve) => void written.push(resolve)));
    await typeInEditor("main.tex", "x");
    const save = screen.getByRole("button", { name: "Save" });
    const button = compile();
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    const discard = await screen.findByRole("button", { name: "Discard and Open" });
    // What autosave and an automatic build do by themselves meanwhile.
    fireEvent.click(save);
    await waitFor(() => expect(written).toHaveLength(1));
    await typeInEditor("main.tex", "y");
    fireEvent.click(button);
    await settle();
    await userEvent.click(discard);
    await waitFor(async () => expect((await editor("main.tex")).textContent).not.toContain("x"));
    await act(async () => written[0]!("v2"));
    await settle();
    expect(p.platform.writeText).toHaveBeenCalledTimes(1);
    expect(p.builds).toEqual([]);
  });

  it("can be cancelled", async () => {
    const p = project({}, { build: () => new Promise(() => {}) });
    const cancelBuild = vi.spyOn(p.platform, "cancelBuild");
    await openWorkspace(p);
    await userEvent.click(compile());
    await status("Compiling…");
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await status("Compile cancelled");
    expect(cancelBuild).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
  });

  it("isn't offered while another window has the project", async () => {
    await openWorkspace(project({ readOnly: true, buildTrusted: true }));
    expect(compile().disabled).toBe(true);
    await settle();
    expect(screen.queryByText(/Compil(ing|ed)/)).toBeNull();
  });
});

describe("automatic compiling", () => {
  it("runs nothing by itself in a project that isn't trusted, and says where its PDF is from", async () => {
    const p = await openWorkspace(project());
    await screen.findByText("From your project folder");
    await typeInEditor("main.tex", "two ");
    await settle(1200);
    expect(p.builds).toEqual([]);

    await userEvent.click(compile());
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 1"));
    expect(screen.queryByText("From your project folder")).toBeNull();
  });

  it("shows the last build's PDF when the project opens again", async () => {
    await openWorkspace(project({ builtPdf: { build: 12 } }));
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 12"));
  });

  it("builds a trusted project when it opens, and after changes in and outside the app", async () => {
    const p = await openWorkspace(project({ buildTrusted: true }));
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 1"));
    await typeInEditor("main.tex", "two ");
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 2"), { timeout: 3000 });
    expect(p.builds).toEqual(["one\n", "two one\n"]); // saved first

    // Saving isn't a change of its own, and neither are the settings or the PDF next to the source.
    act(() => p.platform.filesChanged({ paths: ["main.tex", "main.pdf", "main.aux"] }));
    await settle(1200);
    expect(p.builds).toHaveLength(2);
    act(() => p.platform.filesChanged({ paths: ["figures/plot.png"] }));
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 3"), { timeout: 3000 });
  });

  it("waits until LaTeX is found, and does nothing without it", async () => {
    const issue = { severity: "error" as const, message: "latexmk is missing", setting: null, program: "latexmk" as const };
    let found!: (missing: boolean) => void;
    const checkToolchain = () =>
      new Promise<ReturnType<typeof sampleToolchain>>((resolve) => {
        found = (missing) =>
          resolve(missing ? sampleToolchain(["latexmk"], { issues: [issue] }) : sampleToolchain());
      });
    const p = await openWorkspace(project({ buildTrusted: true }, { checkToolchain }));
    await settle();
    expect(p.builds).toEqual([]);
    act(() => found(true));
    await screen.findByText("LaTeX: 1 problem");
    await settle();
    expect(p.builds).toEqual([]);

    await userEvent.click(screen.getByRole("button", { name: "LaTeX: 1 problem" }));
    await userEvent.click(screen.getByRole("button", { name: "Check Again" }));
    await settle();
    act(() => found(false));
    await waitFor(() => expect(p.builds).toHaveLength(1));
  });

  it("starts once the project is trusted, and can be turned off for good", async () => {
    const p = await openWorkspace(project());
    await userEvent.click(await screen.findByRole("button", { name: "TeX Live 2026" }));
    const dialog = await screen.findByRole("dialog", { name: "Compile Settings" });
    const automatic = within(dialog).getByRole<HTMLInputElement>("checkbox", { name: /Compile when I stop typing/ });
    expect(automatic).toMatchObject({ checked: false, disabled: true });
    await userEvent.click(within(dialog).getByRole("checkbox", { name: /Trust this project/ }));
    await waitFor(() => expect(p.builds).toHaveLength(1));
    expect(automatic).toMatchObject({ checked: true, disabled: false });

    await userEvent.click(automatic);
    expect(automatic.checked).toBe(false);
    await userEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await typeInEditor("main.tex", "two ");
    await settle(1200);
    expect(p.builds).toHaveLength(1);

    cleanup();
    const later = await openWorkspace(project({ buildTrusted: true }));
    await settle();
    expect(later.builds).toEqual([]);
  });

  it("goes on with the build under way when how it runs is changed", async () => {
    let finish!: () => void;
    const build = () => new Promise<BuildReport>((resolve) => (finish = () => resolve(sampleBuild({ built: { build: 7 } }))));
    const p = project({ buildTrusted: true }, { build });
    const startBuild = vi.spyOn(p.platform, "startBuild");
    await openWorkspace(p);
    await status("Compiling…");
    await userEvent.click(await screen.findByRole("button", { name: "TeX Live 2026" }));
    const dialog = await screen.findByRole("dialog", { name: "Compile Settings" });
    await userEvent.click(within(dialog).getByRole("checkbox", { name: /Compile when I stop typing/ }));
    await status("Compiling…");
    act(() => finish());
    await waitFor(() => expect(shown()).toBe("%PDF-1.7 build 7"));
    expect(startBuild).toHaveBeenCalledTimes(1);
  });

  it("says when a build couldn't run", async () => {
    const startBuild = async () => {
      throw new PlatformError("processFailed", "Biber is not installed");
    };
    await openWorkspace(project({ buildTrusted: true }, { startBuild }));
    await screen.findByText("Biber is not installed");
  });
});
