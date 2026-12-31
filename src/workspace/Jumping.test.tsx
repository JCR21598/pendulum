// Going from the source to the PDF and back, and which PDF that is about.
import { act, cleanup, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type PdfPlace, PlatformError, type SourcePlace, type WorkspaceInfo } from "../platform";
import { type FakePlatform, sampleBuild } from "../test/fakePlatform";
import { fakeProject } from "../test/fakeProject";
import { editor, editorView, openWorkspace } from "../test/workspace";

const viewer = await vi.hoisted(async () => (await import("../test/fakeViewer")).fakeViewer());
vi.mock("./pdf/viewer", async () => (await import("../test/fakeViewer")).fakeViewerModule(viewer));

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  viewer.pointAt.mockReturnValue(null);
});

const NESTED = "Kapitel eins/Einführung.tex";
const FILES = { "main.tex": "one\ntwo\nthree\n", "other.tex": "other\n", [NESTED]: "eins\n  zwei\ndrei\n" };
const PLACE: PdfPlace = { page: 4, x: 72, y: 300, width: 400, height: 12 };

async function open(overrides: Partial<FakePlatform> = {}, info: Partial<WorkspaceInfo> = { builtPdf: { build: 7 } }) {
  const p = fakeProject(FILES, overrides);
  const openIt = p.platform.openWorkspace;
  p.platform.openWorkspace = async () => ({ ...(await openIt()), ...info });
  await openWorkspace(p);
  await screen.findByRole("region", { name: "PDF preview, 1 pages" });
  return p;
}
const showInPdf = async () => userEvent.click(await screen.findByRole("button", { name: /Show in PDF/ }));
const cursorTo = async (path: string, line: number) => {
  const view = await editorView(path);
  act(() => view.dispatch({ selection: { anchor: view.state.doc.line(line).from } }));
};
/** Double-click the PDF at a point of page 4. */
const pick = async () => {
  viewer.pointAt.mockReturnValue({ page: 4, x: 100, y: 305 });
  await userEvent.dblClick(screen.getByRole("region", { name: /PDF preview/ }));
};
const cursorLine = async (path: string) => {
  const { state } = await editorView(path);
  return state.doc.lineAt(state.selection.main.head).number;
};

describe("from the source to the PDF", () => {
  it("shows the place of the cursor's line in the PDF on screen", async () => {
    const findInPdf = vi.fn(async () => PLACE);
    await open({ findInPdf });
    await cursorTo("main.tex", 3);
    await showInPdf();
    await waitFor(() => expect(viewer.reveal).toHaveBeenCalledWith(PLACE));
    expect(findInPdf).toHaveBeenCalledWith(7, "main.tex", 3);
  });

  it("says when nothing in the PDF comes from the file, until a jump that works", async () => {
    const findInPdf = vi.fn(async (): Promise<PdfPlace | null> => null);
    await open({ findInPdf });
    await showInPdf();
    await screen.findByText("Nothing in the PDF comes from main.tex.");
    expect(viewer.reveal).not.toHaveBeenCalled();
    findInPdf.mockResolvedValue(PLACE);
    await showInPdf();
    await waitFor(() => expect(screen.queryByText(/Nothing in the PDF/)).toBeNull());
  });

  it("asks nothing about a PDF that wasn't made here", async () => {
    const findInPdf = vi.fn(async () => PLACE);
    await open({ findInPdf }, {});
    await showInPdf();
    await screen.findByText(/This PDF wasn't made here/);
    expect(findInPdf).not.toHaveBeenCalled();
  });

  it("asks again when a newer build takes the PDF's place meanwhile", async () => {
    let refuse!: () => void;
    const findInPdf = vi.fn((build: number) =>
      build === 7
        ? new Promise<PdfPlace>((_, reject) => (refuse = () => reject(new PlatformError("notFound", "that build's PDF was replaced"))))
        : Promise.resolve(PLACE),
    );
    await open({ findInPdf, build: async () => sampleBuild({ built: { build: 8 } }) });
    await showInPdf();
    expect(findInPdf).toHaveBeenCalledTimes(1);
    let draw!: () => void;
    viewer.drawn.mockImplementationOnce(() => new Promise<void>((resolve) => (draw = resolve)));
    await userEvent.click(screen.getByRole("button", { name: "Compile" }));
    await waitFor(() => expect(draw).toBeDefined());
    refuse();
    await waitFor(() => expect(viewer.reveal).toHaveBeenCalledWith(PLACE));
    expect(findInPdf.mock.lastCall![0]).toBe(8);
    act(() => draw());
    expect(screen.queryByText(/could not be looked up/)).toBeNull();
  });

  it("goes only where the last jump leads", async () => {
    const answers: ((place: PdfPlace) => void)[] = [];
    await open({ findInPdf: () => new Promise<PdfPlace>((resolve) => answers.push(resolve)) });
    await showInPdf();
    await showInPdf();
    await waitFor(() => expect(answers).toHaveLength(2));
    const last = { ...PLACE, page: 9 };
    answers[1]!(last);
    answers[0]!(PLACE);
    await waitFor(() => expect(viewer.reveal).toHaveBeenCalled());
    expect(viewer.reveal.mock.calls).toEqual([[last]]);
  });

  it("says why a place can't be looked up", async () => {
    await open({
      findInPdf: async () => {
        throw new PlatformError("io", "the SyncTeX data is damaged");
      },
    });
    await showInPdf();
    await screen.findByText("The place could not be looked up: the SyncTeX data is damaged.");
  });
});

describe("from the PDF to the source", () => {
  it("opens the file, also one with spaces and accents in its path, with the cursor on the line", async () => {
    const findInSource = vi.fn(async (): Promise<SourcePlace | null> => ({ path: NESTED, line: 2 }));
    await open({ findInSource });
    await pick();
    const source = await editor(NESTED);
    expect(findInSource).toHaveBeenCalledWith(7, 4, 100, 305);
    expect(await cursorLine(NESTED)).toBe(2);
    expect((await editorView(NESTED)).state.selection.main.head).toBe("eins\n  ".length);
    await waitFor(() => expect(document.activeElement).toBe(source));

    // Again, now that it is open, and shorter than it was when it was compiled.
    await cursorTo(NESTED, 1);
    findInSource.mockResolvedValue({ path: NESTED, line: 80 });
    await pick();
    await waitFor(async () => expect(await cursorLine(NESTED)).toBe(4));
  });

  it("doesn't open the file any more once a later jump went elsewhere", async () => {
    let read!: () => void;
    const p = await open({ findInSource: async () => ({ path: NESTED, line: 2 }), findInPdf: async () => PLACE });
    const readText = p.platform.readText;
    p.platform.readText = async (path) => {
      if (path === NESTED) await new Promise<void>((resolve) => (read = resolve));
      return readText(path);
    };
    await pick();
    await waitFor(() => expect(read).toBeDefined());
    await showInPdf();
    await waitFor(() => expect(viewer.reveal).toHaveBeenCalled());
    await act(async () => read());
    await act(() => new Promise((resolve) => setTimeout(resolve, 30)));
    await editor("main.tex");
    expect(screen.queryByRole("textbox", { name: `Source: ${NESTED}` })).toBeNull();
  });

  it("doesn't take the user away from a file they went to meanwhile", async () => {
    let answer!: (place: SourcePlace) => void;
    const ask = async () => {
      await pick();
      await waitFor(() => expect(answer).toBeDefined());
    };
    const p = await open({ findInSource: () => new Promise<SourcePlace>((resolve) => (answer = resolve)) });
    await ask();
    answer({ path: NESTED, line: 2 });
    await editor(NESTED);
    answer = undefined!;

    // Both files are open now.
    await ask();
    await userEvent.click(screen.getByRole("tab", { name: /main\.tex/ }));
    await act(async () => answer({ path: NESTED, line: 3 }));
    await editor("main.tex");
    expect(screen.queryByRole("textbox", { name: `Source: ${NESTED}` })).toBeNull();
    answer = undefined!;

    // And the one they chose is still being read.
    let read!: () => void;
    const readText = p.platform.readText;
    p.platform.readText = async (path) => {
      if (path === "other.tex") await new Promise<void>((resolve) => (read = resolve));
      return readText(path);
    };
    await ask();
    await userEvent.click(screen.getByRole("treeitem", { name: /other\.tex/ }));
    await waitFor(() => expect(read).toBeDefined());
    await act(async () => answer({ path: NESTED, line: 3 }));
    await act(async () => read());
    await editor("other.tex");
  });

  it("says when that has no source in the project, and stays where it is", async () => {
    await open();
    await pick();
    await screen.findByText("That part of the PDF doesn't come from a file of the project.");
    await editor("main.tex");
  });
});

describe("another project", () => {
  it("never shows or asks about the PDF of the one before, whatever becomes of its own", async () => {
    const findInSource = vi.fn(async () => null);
    const p = await open({ findInSource });
    const { PdfViewer } = await import("./pdf/viewer");
    vi.mocked(PdfViewer.create).mockRejectedValueOnce(new Error("Invalid PDF structure."));
    const first = p.platform.openWorkspace;
    p.platform.openWorkspace = async () => ({ ...(await first()), session: 2, name: "Other" });
    p.platform.chooseProject = () => p.platform.openWorkspace();
    await userEvent.click(screen.getByRole("button", { name: /Open Folder/ }));
    await screen.findByText("The PDF could not be displayed: Invalid PDF structure.");
    expect(viewer.destroy).toHaveBeenCalled();
    expect(screen.queryByRole("region", { name: "PDF preview, 1 pages" })).toBeNull();
    await pick();
    expect(findInSource).not.toHaveBeenCalled();
  });
});

describe("a PDF that can't be read", () => {
  it("leaves the one before it on screen, and says why", async () => {
    await open({
      build: async () => sampleBuild({ built: { build: 8 } }),
      readBuiltPdf: async (build) => {
        if (build === 8) throw new PlatformError("io", "the disk is full");
        return new TextEncoder().encode("%PDF-1.7");
      },
    });
    await userEvent.click(screen.getByRole("button", { name: "Compile" }));
    const alert = await screen.findByText(/The new PDF could not be displayed, so this is still the one before it: .*the disk is full/);
    expect(alert.getAttribute("role")).toBe("alert");
    expect(viewer.destroy).not.toHaveBeenCalled();
    await screen.findByRole("region", { name: "PDF preview, 1 pages" });
  });
});
