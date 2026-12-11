import { type Platform, PlatformError } from "../platform/platform";

export const SAMPLE_SOURCE = "\\documentclass[11pt]{article}\n\\begin{document}\nHello\n\\end{document}\n";

/** An in-memory platform for component tests. Override any method to simulate failures. */
export function fakePlatform(overrides: Partial<Platform> = {}): Platform {
  return {
    diagnostics: "off",
    qa: false,
    openWorkspace: async () => ({ name: "Sample paper", mainFile: "main.tex", pdfFile: "main.pdf" }),
    readText: async (path) => {
      if (path !== "main.tex") throw new PlatformError("notFound", `${path} does not exist`);
      return { path, text: SAMPLE_SOURCE };
    },
    writeText: async () => {},
    readPdf: async () => new TextEncoder().encode("%PDF-1.7\n%%EOF"),
    detectToolchain: async () => ({ latexmk: { found: true, version: "4.86a" } }),
    reportDiagnostics: async () => {},
    qaReply: async () => {},
    ...overrides,
  };
}
