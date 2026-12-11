import type { WorkspaceInfo } from "../platform/bindings";
import { type Platform, PlatformError } from "../platform/platform";

export const SAMPLE_SOURCE = "\\documentclass[11pt]{article}\n\\begin{document}\nHello\n\\end{document}\n";

/** The sample workspace as the core describes it, with any fields replaced. */
export function sampleWorkspace(overrides: Partial<WorkspaceInfo> = {}): WorkspaceInfo {
  return {
    name: "Sample paper",
    location: "/projects/sample",
    mainFile: "main.tex",
    pdfFile: "main.pdf",
    settings: { mainFile: "main.tex", engine: "pdflatex", bibliography: "auto", hasFile: false, writable: true, issues: [] },
    ...overrides,
  };
}

const unsupported = async (): Promise<never> => {
  throw new PlatformError("forbidden", "Not supported by this fake; use fakeProject.");
};

/** An in-memory platform for component tests. Override any method to simulate failures. */
export function fakePlatform(overrides: Partial<Platform> = {}): Platform {
  return {
    diagnostics: "off",
    qa: false,
    openWorkspace: async () => sampleWorkspace(),
    readText: async (path) => {
      if (path !== "main.tex") throw new PlatformError("notFound", `${path} does not exist`);
      return { path, text: SAMPLE_SOURCE };
    },
    writeText: async () => {},
    readPdf: async () => new TextEncoder().encode("%PDF-1.7\n%%EOF"),
    listFolder: async (path) => ({
      path,
      entries: path === "" ? [{ name: "main.tex", path: "main.tex", kind: "file" }] : [],
      truncated: false,
    }),
    createFile: unsupported,
    createFolder: unsupported,
    moveEntry: unsupported,
    trashEntry: unsupported,
    chooseProject: async () => null,
    recentProjects: async () => [],
    openRecentProject: unsupported,
    forgetRecentProject: async () => [],
    updateSettings: unsupported,
    detectToolchain: async () => ({ latexmk: { found: true, version: "4.86a" } }),
    reportDiagnostics: async () => {},
    qaReply: async () => {},
    ...overrides,
  };
}
