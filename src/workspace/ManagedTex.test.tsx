// Pendulum's own TeX Live through the whole workspace: offered, installed, extended and removed.
import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type ManagedTexStatus, PlatformError, type TexPackage } from "../platform";
import { type FakePlatform, sampleBuild, sampleTex, sampleToolchain } from "../test/fakePlatform";
import { fakeProject } from "../test/fakeProject";
import { openWorkspace } from "../test/workspace";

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
afterEach(cleanup);

type Work = NonNullable<ManagedTexStatus["work"]>;
const work = (change: Partial<Work> = {}): Work => ({
  kind: "install",
  step: "downloading",
  done: 50e6,
  total: 227e6,
  packages: [],
  cancelling: false,
  ...change,
});
const installed = (change: Partial<NonNullable<ManagedTexStatus["installed"]>> = {}) => ({
  release: "2025",
  location: "/data/tex/2025-1",
  packages: 452,
  diskBytes: 462e6,
  outdated: false,
  damaged: false,
  unfinished: [],
  ...change,
});

const NOTHING = sampleToolchain(["latexmk", "pdflatex", "xelatex", "lualatex", "bibtex", "biber", "synctex"], {
  distribution: null,
  managedHelps: true,
  issues: [{ severity: "error", setting: null, program: null, message: "No TeX installation was found." }],
});
const MANAGED = sampleToolchain([], { managed: true });

/** A computer whose TeX is what `tex` says now. Tests move it on by replacing its status. */
async function computer(status: ManagedTexStatus, overrides: Partial<FakePlatform> = {}) {
  const tex = { status };
  /** Take a request on: from then on, this is being done. */
  const begin = (change: Partial<Work>) => vi.fn(async () => (tex.status = { ...tex.status, problem: null, work: work(change) }));
  const calls = {
    installTex: begin({}),
    addTexPackages: begin({ kind: "addPackages", total: 1e5, done: 0 }),
    removeTex: begin({ kind: "remove", step: "finishing", done: 0, total: 0 }),
    cancelTex: vi.fn(async () => (tex.status = { ...tex.status, work: tex.status.work && { ...tex.status.work, cancelling: true } })),
  };
  const p = fakeProject(
    { "main.tex": "one\n" },
    {
      readTex: async () => tex.status,
      checkToolchain: vi.fn(async () => (tex.status.installed && !tex.status.installed.damaged ? MANAGED : NOTHING)),
      ...calls,
      ...overrides,
    },
  );
  await openWorkspace(p);
  return { tex, ...calls, platform: p.platform };
}

/** The part of Compile Settings that is about it. */
async function settings(badge: string | RegExp) {
  await userEvent.click(await screen.findByRole("button", { name: badge }));
  return within(await screen.findByRole("group", { name: "Pendulum's LaTeX" }));
}
const button = (name: string | RegExp) => screen.findByRole("button", { name });

describe("Installing LaTeX", () => {
  it("is offered where there is none, says what it takes, and starts only when asked", async () => {
    const { tex, installTex, platform } = await computer(sampleTex());
    const panel = await settings("Install LaTeX…");
    expect(panel.getByText(/about\s*227 MB/).textContent).toMatch(/public TeX archives.*about 450 MB.*no administrator password/);
    expect(installTex).not.toHaveBeenCalled();
    await userEvent.click(panel.getByRole("button", { name: "Install LaTeX" }));
    expect(installTex).toHaveBeenCalledOnce();
    await panel.findByText("Downloading: 50 MB of 227 MB");
    expect(panel.getByRole<HTMLProgressElement>("progressbar").value).toBe(50e6);
    expect(panel.queryByRole("button", { name: "Install LaTeX" })).toBeNull();
    await button("Installing LaTeX…");

    tex.status = sampleTex({ work: work({ step: "installing", done: 12, total: 452 }) });
    await panel.findByText("Installing: 12 of 452 packages");
    tex.status = sampleTex({ work: work({ step: "finishing", done: 0, total: 0 }) });
    await panel.findByText(/^Preparing LaTeX/);
    expect(panel.getByRole("progressbar").hasAttribute("value")).toBe(false);

    // Once it is there, it is looked for again and used.
    expect(platform.checkToolchain).toHaveBeenCalledOnce();
    tex.status = sampleTex({ installed: installed() });
    await screen.findByText(/Everything this project needs is installed/);
    expect(platform.checkToolchain).toHaveBeenCalledTimes(2);
    expect(panel.getByText(/TeX Live 2025, 452 packages, 462 MB/)).toBeTruthy();
    expect(panel.getByText("/data/tex/2025-1")).toBeTruthy();
  });

  it("isn't mentioned where another TeX installation does", async () => {
    await computer(sampleTex(), { checkToolchain: async () => sampleToolchain() });
    await userEvent.click(await button("TeX Live 2026"));
    await screen.findByText(/Everything this project needs is installed/);
    expect(screen.queryByRole("group", { name: "Pendulum's LaTeX" })).toBeNull();
  });

  it("isn't offered on computers it doesn't work on, or without a core that can", async () => {
    await computer(sampleTex({ available: false }));
    await button("LaTeX: 1 problem");
    cleanup();
    const failing = vi.spyOn(console, "error").mockImplementation(() => {});
    await computer(sampleTex(), {
      readTex: async () => {
        throw new PlatformError("forbidden", "installing LaTeX is not available");
      },
    });
    await userEvent.click(await button("LaTeX: 1 problem"));
    expect(screen.queryByRole("group", { name: "Pendulum's LaTeX" })).toBeNull();
    failing.mockRestore();
  });

  it("can be cancelled, and goes on from what was downloaded", async () => {
    const { tex, cancelTex, installTex } = await computer(sampleTex());
    const panel = await settings("Install LaTeX…");
    await userEvent.click(panel.getByRole("button", { name: "Install LaTeX" }));
    await userEvent.click(await panel.findByRole("button", { name: "Cancel" }));
    expect(cancelTex).toHaveBeenCalledOnce();
    await panel.findByText("Stopping…");
    const kept = sampleTex();
    tex.status = { ...kept, offer: { ...kept.offer, keptBytes: 80e6 } };
    await userEvent.click(await panel.findByRole("button", { name: "Resume Installation" }));
    expect(installTex).toHaveBeenCalledTimes(2);
  });

  it("says why it failed, and can be tried again", async () => {
    const { tex, installTex } = await computer(sampleTex());
    const panel = await settings("Install LaTeX…");
    await userEvent.click(panel.getByRole("button", { name: "Install LaTeX" }));
    tex.status = sampleTex({ problem: { code: "io", message: "The disk is full." } });
    expect((await panel.findByRole("alert")).textContent).toBe("The disk is full.");
    installTex.mockRejectedValueOnce(new PlatformError("notFound", "LaTeX needs Perl."));
    await userEvent.click(panel.getByRole("button", { name: "Install LaTeX" }));
    await waitFor(() => expect(panel.getByRole("alert").textContent).toBe("LaTeX needs Perl."));
    await userEvent.click(panel.getByRole("button", { name: "Install LaTeX" }));
    await panel.findByText(/^Downloading/);
    expect(panel.queryByRole("alert")).toBeNull();
  });

  it("waits for another window that is at it", async () => {
    const { tex } = await computer(sampleTex({ busyElsewhere: true }));
    const panel = await settings("Install LaTeX…");
    expect(panel.getByRole("status").textContent).toContain("Another Pendulum window");
    expect(panel.queryAllByRole("button")).toEqual([]);
    tex.status = sampleTex({ installed: installed() });
    await waitFor(() => expect(panel.getByText(/452 packages/)).toBeTruthy(), { timeout: 4000 });
    await screen.findByText(/Everything this project needs is installed/);
  });
});

describe("An installed LaTeX", () => {
  it("is removed only after a second look", async () => {
    const { tex, removeTex } = await computer(sampleTex({ installed: installed() }));
    const panel = await settings("TeX Live 2026");
    await userEvent.click(panel.getByRole("button", { name: "Remove…" }));
    expect(panel.getByText(/free 462 MB\? Projects and other TeX installations stay/)).toBeTruthy();
    await userEvent.click(panel.getByRole("button", { name: "Keep It" }));
    expect(removeTex).not.toHaveBeenCalled();
    await userEvent.click(panel.getByRole("button", { name: "Remove…" }));
    await userEvent.click(panel.getByRole("button", { name: "Remove LaTeX" }));
    expect(removeTex).toHaveBeenCalledOnce();
    await panel.findByText("Removing LaTeX…");
    expect(panel.queryByRole("button", { name: "Cancel" })).toBeNull();
    tex.status = sampleTex();
    await button("Install LaTeX"); // offered again once it is clear that nothing else is there
  });

  it.each([
    ["an older one is updated", { outdated: true }, "Update LaTeX", "installTex"],
    ["a damaged one is installed again", { damaged: true }, "Install Again", "installTex"],
    ["packages that were half added are finished", { unfinished: ["chemfig"] }, "Finish Adding", "addTexPackages"],
  ] as const)("%s", async (_what, change, name, call) => {
    const c = await computer(sampleTex({ installed: installed(change as Parameters<typeof installed>[0]) }));
    const panel = await settings(/^(TeX Live 2026|LaTeX: 1 problem)$/);
    await userEvent.click(panel.getByRole("button", { name }));
    expect(c[call]).toHaveBeenCalledOnce();
    if (call === "addTexPackages") expect(c.addTexPackages).toHaveBeenCalledWith(["chemfig"]);
  });
});

describe("A missing package", () => {
  const CHEMFIG: TexPackage = { name: "chemfig", summary: "Draw molecules", files: ["chemfig.sty"], downloadBytes: 25e3 };
  const failed = () =>
    sampleBuild({
      outcome: "failed",
      built: null,
      missingFiles: ["chemfig.sty"],
      diagnostics: [{ severity: "error", message: "LaTeX Error: File `chemfig.sty' not found.", file: "main.tex", line: 2 }],
    });

  async function missing(overrides: Partial<FakePlatform> = {}) {
    const state = { added: false };
    const build = vi.fn(async () => (state.added ? sampleBuild() : failed()));
    const findTexPackages = vi.fn(async () => [CHEMFIG]);
    const c = await computer(sampleTex({ installed: installed() }), { build, findTexPackages, ...overrides });
    await button(/TeX Live|LaTeX/);
    await userEvent.click(screen.getByRole("button", { name: "Compile" }));
    return { ...c, state, build, findTexPackages };
  }

  it("is named with its size, added when the user says so, and the document compiled again", async () => {
    const { tex, addTexPackages, build, findTexPackages, state } = await missing();
    const install = await button("Install and Compile (25 KB)");
    expect(findTexPackages).toHaveBeenCalledWith(["chemfig.sty"]);
    expect(screen.getByText(/This document needs chemfig, which isn't installed/)).toBeTruthy();
    expect(addTexPackages).not.toHaveBeenCalled();
    await userEvent.click(install);
    expect(addTexPackages).toHaveBeenCalledWith(["chemfig"]);
    await screen.findByText("Adding chemfig");
    expect(build).toHaveBeenCalledOnce();
    state.added = true;
    tex.status = sampleTex({ installed: installed({ packages: 453 }) });
    await screen.findByText(/^Compiled in/);
    expect(build).toHaveBeenCalledTimes(2);
    expect(screen.queryByText(/This document needs/)).toBeNull();
  });

  it("can be tried again when it couldn't be added, and isn't compiled for", async () => {
    const { tex, build } = await missing();
    await userEvent.click(await button(/^Install and Compile/));
    tex.status = sampleTex({ installed: installed(), problem: { code: "io", message: "The download stopped." } });
    await screen.findByText(/needs chemfig, which isn't installed\. The download stopped\./);
    await button(/^Install and Compile/);
    expect(build).toHaveBeenCalledOnce();
  });

  it("isn't compiled for after cancelling", async () => {
    const { tex, build, cancelTex } = await missing();
    await userEvent.click(await button(/^Install and Compile/));
    await userEvent.click(within(await screen.findByRole("group", { name: "Adding packages" })).getByRole("button", { name: "Cancel" }));
    expect(cancelTex).toHaveBeenCalledOnce();
    tex.status = sampleTex({ installed: installed() });
    await button(/^Install and Compile/);
    expect(build).toHaveBeenCalledOnce();
    await userEvent.click(await button("Dismiss missing packages"));
    expect(screen.queryByText(/This document needs/)).toBeNull();
  });

  it("isn't offered for another TeX installation, which Pendulum doesn't change", async () => {
    const { findTexPackages } = await missing({ checkToolchain: async () => sampleToolchain() });
    await screen.findByText(/^Compile failed/);
    await act(() => new Promise((resolve) => setTimeout(resolve, 30)));
    expect(findTexPackages).not.toHaveBeenCalled();
  });
});
