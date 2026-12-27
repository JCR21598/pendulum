import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SettingsUpdate, ToolchainIssue, ToolchainStatus, WorkspaceInfo } from "../platform/bindings";
import { PlatformProvider } from "../platform/context";
import { type Platform, PlatformError } from "../platform/platform";
import { type FakePlatform, fakePlatform, sampleToolchain, sampleWorkspace } from "../test/fakePlatform";
import { fakeProject } from "../test/fakeProject";
import { contextMenu, editor, editorView, item, openWorkspace, typeInEditor } from "../test/workspace";
import { Workspace } from "./Workspace";

vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
  openPdf: vi.fn(async () => ({ numPages: 1 })),
  closePdf: vi.fn(async () => {}),
  PdfViewer: {
    create: vi.fn(async () => ({
      pageCount: 1,
      scale: 1,
      fitWidth: true,
      firstRender: Promise.resolve(1),
      zoomBy: vi.fn(),
      fitToWidth: vi.fn(),
      onChange: vi.fn(() => () => {}),
      destroy: vi.fn(),
    })),
  },
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderWorkspace(platform: Platform) {
  return render(
    <PlatformProvider platform={platform}>
      <Workspace />
    </PlatformProvider>,
  );
}

/** Opens the dialog from the header badge once detection has finished. */
async function openSettings(badge = "TeX Live 2026") {
  await userEvent.click(await screen.findByRole("button", { name: badge }));
  return screen.getByRole("dialog", { name: "Compile Settings" });
}

const field = (dialog: HTMLElement, name: string) =>
  within(dialog).getByRole("combobox", { name }) as HTMLButtonElement;
const labels = () => screen.getAllByRole("option").map((o) => o.textContent);

/** Picks `option` in the dropdown called `name`. */
async function choose(dialog: HTMLElement, name: string, option: string) {
  await userEvent.click(field(dialog, name));
  await userEvent.click(screen.getByRole("option", { name: option }));
}

/** A platform whose settings updates are applied to the workspace it reports, like the core. */
function savingPlatform(start: WorkspaceInfo, overrides: Partial<FakePlatform> = {}) {
  let info = start;
  const updateSettings = vi.fn(async (update: SettingsUpdate) => {
    const main = update.mainFile ?? info.settings.mainFile;
    info = {
      ...info,
      mainFile: main,
      pdfFile: main?.replace(/\.tex$/, ".pdf") ?? null,
      settings: {
        ...info.settings,
        mainFile: main,
        engine: update.engine ?? info.settings.engine,
        bibliography: update.bibliography ?? info.settings.bibliography,
        mainCandidates: main ? [] : info.settings.mainCandidates,
        hasFile: true,
        issues: main ? [] : info.settings.issues,
      },
    };
    return info;
  });
  const platform = fakePlatform({ openWorkspace: async () => info, updateSettings, ...overrides });
  return { platform, updateSettings };
}

describe("Compile settings", () => {
  it("lists every program with its use and version, and where they are", async () => {
    renderWorkspace(fakePlatform({ checkToolchain: async () => sampleToolchain(["biber"]) }));
    const dialog = await openSettings();

    const rows = within(dialog).getAllByRole("row").slice(1);
    const cells = rows.map((row) => within(row).getAllByRole("cell").map((cell) => cell.textContent));
    expect(rows.map((row) => within(row).getByRole("rowheader").textContent)).toEqual([
      "latexmk",
      "pdfLaTeX",
      "XeLaTeX",
      "LuaLaTeX",
      "BibTeX",
      "Biber",
      "SyncTeX",
    ]);
    expect(cells[0]).toEqual(["Runs the other programs in the right order", "4.87"]);
    // Without the TeX and e-TeX versions the engine's banner puts before its own.
    expect(cells[1]![1]).toBe("1.40.29");
    expect(cells[5]![1]).toBe("not found");
    expect(within(dialog).getByText("/usr/local/texlive/2026/bin")).toBeTruthy();
    expect(within(dialog).getByText("Everything this project needs is installed.")).toBeTruthy();
    expect(within(dialog).getByRole("heading", { name: /^TeX installation/ }).textContent).toBe(
      "TeX installation · TeX Live 2026",
    );
  });

  it("trusts the project's build settings at once, keeping unsaved changes in the dialog", async () => {
    let info = sampleWorkspace();
    const setBuildTrust = vi.fn(async (buildTrusted: boolean) => (info = { ...info, buildTrusted }));
    const { platform, updateSettings } = savingPlatform(info, { setBuildTrust });
    renderWorkspace(platform);
    const dialog = await openSettings();
    const trust = within(dialog).getByRole("checkbox", { name: "Trust this project's own build settings" });
    expect((trust as HTMLInputElement).checked).toBe(false);
    expect(trust.getAttribute("aria-describedby")).toBeTruthy();

    await choose(dialog, "Engine", "XeLaTeX");
    await userEvent.click(trust);
    expect(setBuildTrust).toHaveBeenCalledWith(true);
    await waitFor(() => expect((trust as HTMLInputElement).checked).toBe(true));
    expect(field(dialog, "Engine").textContent).toBe("XeLaTeX");
    expect(updateSettings).not.toHaveBeenCalled();

    await userEvent.click(trust);
    expect(setBuildTrust).toHaveBeenLastCalledWith(false);
    await waitFor(() => expect((trust as HTMLInputElement).checked).toBe(false));
  });

  it("stays untrusted and says why when the choice can't be saved", async () => {
    const setBuildTrust = vi.fn(async () => {
      throw new PlatformError("io", "the build trust choice could not be saved");
    });
    renderWorkspace(fakePlatform({ setBuildTrust }));
    const dialog = await openSettings();
    const trust = within(dialog).getByRole<HTMLInputElement>("checkbox", { name: /Trust this project/ });
    await userEvent.click(trust);
    expect((await within(dialog).findByRole("alert")).textContent).toContain("could not be saved");
    expect(trust.checked).toBe(false);
    expect(trust.disabled).toBe(false);
  });

  it("shows a missing sandbox as a problem that blocks builds", async () => {
    const message = "Builds are blocked because Pendulum can't isolate them on this computer.";
    const issues: ToolchainIssue[] = [{ severity: "error", setting: null, program: null, message }];
    renderWorkspace(fakePlatform({ checkToolchain: async () => sampleToolchain([], { isolated: false, issues }) }));
    const dialog = await openSettings("LaTeX: 1 problem");
    const problems = within(dialog).getByRole("list", { name: "Build problems" });
    expect(within(problems).getByText(message).className).toBe("issue-error");
  });

  it("says which programs are in another folder", async () => {
    const status = sampleToolchain();
    status.tools.find((t) => t.program === "biber")!.path = "/opt/biber/bin/biber";
    renderWorkspace(fakePlatform({ checkToolchain: async () => status }));
    const dialog = await openSettings();
    expect(within(dialog).getByText("/opt/biber/bin").parentElement!.textContent).toBe("Biber is in /opt/biber/bin");
  });

  it("shows what needs fixing and marks programs that aren't installed", async () => {
    const issues: ToolchainIssue[] = [
      {
        severity: "error",
        setting: "engine",
        program: "xelatex",
        message: "This project uses xelatex, which isn't installed.",
      },
      { severity: "warning", setting: null, program: "synctex", message: "SyncTeX isn't available." },
    ];
    const info = sampleWorkspace();
    info.settings.engine = "xelatex";
    renderWorkspace(
      fakePlatform({
        openWorkspace: async () => info,
        checkToolchain: async () => sampleToolchain(["xelatex", "synctex"], { issues }),
      }),
    );
    const dialog = await openSettings("LaTeX: 1 problem");

    const problems = within(dialog).getByRole("list", { name: "Build problems" });
    expect(within(problems).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "This project uses xelatex, which isn't installed.",
      "SyncTeX isn't available.",
    ]);
    await userEvent.click(field(dialog, "Engine"));
    expect(labels()).toEqual(["pdfLaTeX", "XeLaTeX (not installed)", "LuaLaTeX"]);
  });

  it("saves only the settings that changed, then checks the installation again", async () => {
    const checkToolchain = vi.fn(async () => sampleToolchain());
    const { platform, updateSettings } = savingPlatform(sampleWorkspace(), { checkToolchain });
    renderWorkspace(platform);
    const dialog = await openSettings();
    const save = within(dialog).getByRole("button", { name: "Save" });
    expect((save as HTMLButtonElement).disabled).toBe(true);

    await choose(dialog, "Engine", "LuaLaTeX");
    await choose(dialog, "Bibliography", "Biber");
    await userEvent.click(save);

    expect(updateSettings).toHaveBeenCalledWith({ mainFile: null, engine: "lualatex", bibliography: "biber" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("Compile settings saved.")).toBeTruthy();
    await waitFor(() => expect(checkToolchain).toHaveBeenCalledTimes(2));

    // The dialog opens with what was saved.
    const again = await openSettings();
    expect(field(again, "Engine").textContent).toBe("LuaLaTeX");
    expect(field(again, "Bibliography").textContent).toBe("Biber");
  });

  it("asks for a choice when several files could be the main file", async () => {
    const message = "2 files could be the main file: paper.tex, talk.tex. Choose which one Pendulum builds.";
    const info = sampleWorkspace({ mainFile: null, pdfFile: null });
    info.settings = {
      ...info.settings,
      mainFile: null,
      mainCandidates: ["paper.tex", "talk.tex"],
      issues: [{ field: "mainFile", message }],
    };
    const { platform, updateSettings } = savingPlatform(info);
    renderWorkspace(platform);

    expect(await screen.findByText(message)).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "Choose Main File…" }));
    const dialog = screen.getByRole("dialog", { name: "Compile Settings" });
    const main = field(dialog, "Main file");
    expect(document.activeElement).toBe(main);
    expect(main.textContent).toBe("Choose the main file…");
    await userEvent.click(main);
    expect(labels()).toEqual(["paper.tex", "talk.tex"]);
    expect(within(dialog).getByText(/Choose the file Pendulum builds/)).toBeTruthy();
    expect((within(dialog).getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);

    await userEvent.click(screen.getByRole("option", { name: "talk.tex" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(updateSettings).toHaveBeenCalledWith({ mainFile: "talk.tex", engine: null, bibliography: null });
    await waitFor(() => expect(screen.queryByText(message)).toBeNull());
  });

  it("keeps the last result in place while checking again", async () => {
    let finish: (status: ToolchainStatus) => void = () => {};
    const checkToolchain = vi.fn(async () => sampleToolchain());
    renderWorkspace(fakePlatform({ checkToolchain }));
    const dialog = await openSettings();
    checkToolchain.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
    const button = within(dialog).getByRole("button", { name: "Check Again" });
    await userEvent.click(button);

    expect(within(dialog).getByRole("status").textContent).toBe("Checking the TeX installation…");
    expect(within(dialog).getAllByRole("row")).toHaveLength(8);
    expect(within(dialog).getByText("Everything this project needs is installed.")).toBeTruthy();
    // It keeps focus, and doesn't start a second check.
    expect(document.activeElement).toBe(button);
    await userEvent.click(button);
    expect(checkToolchain).toHaveBeenCalledTimes(2);

    await act(async () => finish(sampleToolchain(["biber"])));
    expect(within(dialog).getByRole("status").textContent).toBe("");
    expect(within(dialog).getByText("not found")).toBeTruthy();
  });

  it("can check again after a check failed", async () => {
    const checkToolchain = vi.fn(async () => sampleToolchain());
    checkToolchain.mockRejectedValueOnce(new Error("crashed"));
    renderWorkspace(fakePlatform({ checkToolchain }));
    const dialog = await openSettings("LaTeX check failed");
    expect(within(dialog).getByRole("alert").textContent).toMatch(/couldn't be checked/);
    await userEvent.click(within(dialog).getByRole("button", { name: "Check Again" }));
    expect(await within(dialog).findByText("Everything this project needs is installed.")).toBeTruthy();
  });

  it("can't change a settings file it can't read", async () => {
    const info = sampleWorkspace();
    info.settings = { ...info.settings, hasFile: true, writable: false };
    renderWorkspace(fakePlatform({ openWorkspace: async () => info }));
    const dialog = await openSettings();
    expect(within(dialog).getByRole("alert").textContent).toMatch(/can't be changed until it is fixed/);
    for (const name of ["Main file", "Engine", "Bibliography"]) {
      expect(field(dialog, name).disabled).toBe(true);
    }
    // Focus still moves into the dialog, to a control that works.
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("keeps the dialog open and says why when saving fails", async () => {
    const updateSettings = vi.fn(async () => {
      throw new Error("pendulum.json is read-only");
    });
    renderWorkspace(fakePlatform({ updateSettings }));
    const dialog = await openSettings();
    await choose(dialog, "Engine", "XeLaTeX");
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    expect((await within(dialog).findByRole("alert")).textContent).toMatch(/could not be saved/);
    expect(screen.getByRole("dialog", { name: "Compile Settings" })).toBeTruthy();
  });
});

/**
 * A project whose `pendulum.json` is read and written like the core does, so edits to the file and
 * changes through the dialog meet on disk.
 */
async function settingsProject(json: string) {
  const p = fakeProject({ "main.tex": "\\documentclass{article}\n", "other.tex": "", "pendulum.json": json });
  const info = (): WorkspaceInfo => {
    const base = sampleWorkspace();
    try {
      const fields = JSON.parse(p.entries.get("pendulum.json")!) as Partial<WorkspaceInfo["settings"]>;
      const mainFile = fields.mainFile ?? "main.tex";
      return { ...base, mainFile, settings: { ...base.settings, hasFile: true, ...fields, mainFile } };
    } catch {
      const issues = [{ field: null, message: "pendulum.json isn't valid JSON." }];
      return { ...base, settings: { ...base.settings, hasFile: true, writable: false, issues } };
    }
  };
  p.platform.openWorkspace = async () => info();
  const updateSettings = vi.fn(async (update: SettingsUpdate) => {
    const fields = JSON.parse(p.entries.get("pendulum.json")!) as Record<string, unknown>;
    for (const [key, value] of Object.entries(update)) if (value !== null) fields[key] = value;
    p.entries.set("pendulum.json", JSON.stringify(fields));
    return info();
  });
  p.platform.updateSettings = updateSettings;
  const checkToolchain = vi.fn(async () => sampleToolchain());
  p.platform.checkToolchain = checkToolchain;
  await openWorkspace(p);
  const disk = () => JSON.parse(p.entries.get("pendulum.json")!) as Record<string, unknown>;
  return { ...p, updateSettings, checkToolchain, disk };
}

async function openSettingsFile() {
  await userEvent.click(await item("pendulum.json"));
  await editor("pendulum.json");
}

const replaceText = async (text: string) => {
  const view = await editorView("pendulum.json");
  act(() => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } }));
};
const saveTab = () => userEvent.click(screen.getByRole("button", { name: "Save" }));
const tabText = async () => (await editorView("pendulum.json")).state.doc.toString();
/** Let everything that can finish do so. */
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 30)));
const engineOf = (dialog: HTMLElement) => field(dialog, "Engine");

describe("Compile settings and the settings file in the editor", () => {
  it("takes in a settings file repaired in the editor", async () => {
    const p = await settingsProject("{ broken");
    await openSettingsFile();
    expect(await screen.findByText("pendulum.json isn't valid JSON.")).toBeTruthy();

    await replaceText('{"engine":"xelatex"}');
    await saveTab();
    await waitFor(() => expect(screen.queryByText("pendulum.json isn't valid JSON.")).toBeNull());
    // The engine changed, so what the project needs is checked again.
    await waitFor(() => expect(p.checkToolchain).toHaveBeenCalledTimes(2));

    const dialog = await openSettings();
    expect(engineOf(dialog).disabled).toBe(false);
    expect(engineOf(dialog).textContent).toBe("XeLaTeX");
  });

  it("Check Again takes in a file fixed outside, keeping choices made in the dialog", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    const dialog = await openSettings();
    await choose(dialog, "Bibliography", "Biber");
    p.entries.set("pendulum.json", '{"engine":"lualatex"}');
    await userEvent.click(within(dialog).getByRole("button", { name: "Check Again" }));
    await waitFor(() => expect(engineOf(dialog).textContent).toBe("LuaLaTeX"));
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    // Only the choice made here is written, not the engine shown before.
    expect(p.updateSettings).toHaveBeenCalledWith({ mainFile: null, engine: null, bibliography: "biber" });
    await waitFor(() => expect(p.disk()).toEqual({ engine: "lualatex", bibliography: "biber" }));
  });

  it("updates an open tab of the file, so saving it later keeps the new settings", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    await openSettingsFile();
    const dialog = await openSettings();
    await choose(dialog, "Engine", "XeLaTeX");
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    expect((await editorView("pendulum.json")).state.doc.toString()).toBe('{"engine":"xelatex"}');
    await typeInEditor("pendulum.json", " ");
    await saveTab();
    await waitFor(() => expect(p.entries.get("pendulum.json")).toBe(' {"engine":"xelatex"}'));
  });

  it("refuses to change settings while the file has unsaved changes", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    await openSettingsFile();
    await typeInEditor("pendulum.json", " ");

    const dialog = await openSettings();
    await choose(dialog, "Engine", "XeLaTeX");
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    expect((await within(dialog).findByRole("alert")).textContent).toMatch(/unsaved changes.*Save or close it first/);
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));

    await contextMenu("other.tex", /main/i);
    expect((await screen.findByText(/could not be set.*unsaved changes/)).textContent).toBeTruthy();
    expect(p.updateSettings).not.toHaveBeenCalled();
    expect((await editorView("pendulum.json")).state.doc.toString()).toBe(' {"engine":"pdflatex"}');
  });

  it("closes the tab when the changed file can't be read again", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    await openSettingsFile();
    await contextMenu("other.tex", /main/i);
    await waitFor(async () => expect((await editorView("pendulum.json")).state.doc.toString()).toContain("other.tex"));

    p.platform.readText = async () => {
      throw new Error("permission denied");
    };
    const dialog = await openSettings();
    await choose(dialog, "Engine", "XeLaTeX");
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("tab", { name: /pendulum\.json/ })).toBeNull());
    expect((await screen.findByText(/pendulum\.json was closed/)).textContent).toMatch(/permission denied/);
  });

  it("Check Again reloads an open tab of a file fixed outside", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    await openSettingsFile();
    p.entries.set("pendulum.json", '{"engine":"xelatex"}');
    const dialog = await openSettings();
    await userEvent.click(within(dialog).getByRole("button", { name: "Check Again" }));
    await waitFor(() => expect(engineOf(dialog).textContent).toBe("XeLaTeX"));
    await waitFor(async () => expect(await tabText()).toBe('{"engine":"xelatex"}'));
    await userEvent.click(within(dialog).getByRole("button", { name: "Close" }));

    await typeInEditor("pendulum.json", " ");
    await saveTab();
    await waitFor(() => expect(p.entries.get("pendulum.json")).toBe(' {"engine":"xelatex"}'));
  });

  it("Check Again keeps unsaved changes and warns that the file changed under them", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    await openSettingsFile();
    await typeInEditor("pendulum.json", " ");
    p.entries.set("pendulum.json", '{"engine":"xelatex"}');
    const dialog = await openSettings();
    await userEvent.click(within(dialog).getByRole("button", { name: "Check Again" }));
    expect(await screen.findByText(/changed on disk while its tab has unsaved changes/)).toBeTruthy();
    expect(await tabText()).toBe(' {"engine":"pdflatex"}');
  });

  it("keeps the latest of two overlapping changes when the first reload is slow", async () => {
    const p = await settingsProject('{"mainFile":"main.tex"}');
    await openSettingsFile();
    const readText = p.platform.readText;
    const held: Array<() => void> = [];
    p.platform.readText = async (path) => {
      const file = await readText(path); // what is on disk now, delivered late
      if (held.length === 0) await new Promise<void>((resolve) => held.push(resolve));
      return file;
    };
    await contextMenu("other.tex", /main/i);
    await waitFor(() => expect(held).toHaveLength(1));
    await contextMenu("main.tex", /main/i);
    await settle();
    held[0]!();

    await waitFor(() => expect(p.updateSettings).toHaveBeenCalledTimes(2));
    await waitFor(async () => expect(await tabText()).toBe('{"mainFile":"main.tex"}'));
    await settle();
    expect(await tabText()).toBe(p.entries.get("pendulum.json"));
    await typeInEditor("pendulum.json", " ");
    await saveTab();
    await waitFor(() => expect(p.entries.get("pendulum.json")).toBe(' {"mainFile":"main.tex"}'));
  });

  it("doesn't let an editor save under way overwrite settings changed after it", async () => {
    const p = await settingsProject('{"engine":"pdflatex"}');
    await openSettingsFile();
    const writeText = p.platform.writeText;
    let finish = () => {};
    p.platform.writeText = async (path, text, version) => {
      await new Promise<void>((resolve) => (finish = resolve));
      return writeText(path, text, version);
    };
    await replaceText('{"engine":"xelatex"}');
    await saveTab();
    await replaceText('{"engine":"pdflatex"}'); // back to the text last known as saved

    const dialog = await openSettings();
    await choose(dialog, "Engine", "LuaLaTeX");
    await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await settle();
    expect(p.updateSettings).not.toHaveBeenCalled(); // waits for the save
    finish();

    // The save wrote xelatex, so the tab's text is now an unsaved change: nothing is overwritten.
    expect((await within(dialog).findByRole("alert")).textContent).toMatch(/unsaved changes/);
    expect(p.updateSettings).not.toHaveBeenCalled();
    expect(p.disk()).toEqual({ engine: "xelatex" });
    expect(await tabText()).toBe('{"engine":"pdflatex"}');
  });

  it("opens the file as it is after a change under way", async () => {
    const p = await settingsProject('{"mainFile":"main.tex"}');
    const { updateSettings } = p;
    let finish = () => {};
    p.platform.updateSettings = async (update) => {
      await new Promise<void>((resolve) => (finish = resolve));
      return updateSettings(update);
    };
    await contextMenu("other.tex", /main/i);
    await userEvent.click(await item("pendulum.json"));
    finish();
    await editor("pendulum.json");
    expect(await tabText()).toBe('{"mainFile":"other.tex"}');
  });

  it("refuses to move the main file while the settings file has unsaved changes", async () => {
    const p = await settingsProject('{"mainFile":"main.tex"}');
    await openSettingsFile();
    await typeInEditor("pendulum.json", " ");
    await contextMenu("main.tex", /rename/i);
    const dialog = screen.getByRole("dialog");
    const name = within(dialog).getByRole("textbox");
    await userEvent.clear(name);
    await userEvent.type(name, "thesis.tex{Enter}");
    expect((await within(dialog).findByRole("alert")).textContent).toMatch(/unsaved changes/);
    expect(p.entries.has("main.tex")).toBe(true);
  });

  it.each([
    ["a settings change", async () => contextMenu("other.tex", /main/i), '{"mainFile":"other.tex"}'],
    [
      "Check Again",
      async (p: { entries: Map<string, string | null> }) => {
        p.entries.set("pendulum.json", '{"mainFile":"main.tex","engine":"xelatex"}');
        const dialog = await openSettings();
        await userEvent.click(within(dialog).getByRole("button", { name: "Check Again" }));
        await userEvent.click(within(dialog).getByRole("button", { name: "Close" }));
      },
      '{"mainFile":"main.tex","engine":"xelatex"}',
    ],
  ])("finishes reloading the tab after %s when choosing another project is cancelled", async (_, start, expected) => {
    const p = await settingsProject('{"mainFile":"main.tex"}');
    await openSettingsFile();
    const readText = p.platform.readText;
    let deliver = () => {};
    p.platform.readText = async (path) => {
      const file = await readText(path);
      await new Promise<void>((resolve) => (deliver = resolve));
      return file;
    };
    let cancel = () => {};
    p.platform.chooseProject = () => new Promise((resolve) => (cancel = () => resolve(null)));

    await start(p);
    await settle();
    await userEvent.click(screen.getByRole("button", { name: /open folder/i }));
    deliver(); // while the folder picker is open
    await settle();
    cancel();
    await settle();

    expect(await tabText()).toBe(expected);
    await typeInEditor("pendulum.json", " ");
    await saveTab();
    await waitFor(() => expect(p.entries.get("pendulum.json")).toBe(` ${expected}`));
  });
});
