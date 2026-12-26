// Measurement and smoke runs (PENDULUM_DIAGNOSTICS=smoke|measure). Timings go to the core, which
// prints them for scripts/measure/run.mjs; the host exits on "done". Never runs in normal sessions.
import type { RefObject } from "react";
import type { Platform, ProjectPlatform, TextFile, WorkspaceInfo } from "../platform";
import type { EditorHandle } from "../workspace/EditorPane";
import type { PdfHandle, PdfTimings } from "../workspace/PdfPane";
import type { LoadTimings } from "../workspace/Workspace";

export interface DiagnosticsContext {
  /** The open project's commands. */
  core: ProjectPlatform;
  load: LoadTimings;
  pdf: PdfTimings;
  source: TextFile;
  info: WorkspaceInfo;
  editorRef: RefObject<EditorHandle | null>;
  pdfRef: RefObject<PdfHandle | null>;
}

const round = (ms: number) => Math.round(ms * 100) / 100;

export async function runDiagnostics(platform: Platform, ctx: DiagnosticsContext) {
  try {
    await platform.reportDiagnostics("ready", {
      "startup.readyMs": round(performance.now()),
      "ipc.workspaceMs": round(ctx.load.workspaceMs),
      "ipc.sourceMs": round(ctx.load.sourceMs),
      "ipc.pdfMs": round(ctx.load.pdfMs),
      "pdf.openMs": round(ctx.pdf.openMs),
      "pdf.firstPageMs": round(ctx.pdf.firstPageMs),
      "pdf.pages": ctx.pdf.pages,
      "source.chars": ctx.source.text.length,
    });
    if (platform.diagnostics === "measure") {
      const { measureWorkload } = await import("./measure");
      for (const [event, metrics] of await measureWorkload(ctx)) {
        await platform.reportDiagnostics(event, metrics);
      }
    }
    await platform.reportDiagnostics("done", {});
  } catch (error) {
    console.error(error);
    await platform.reportDiagnostics("error", {}).catch(() => {});
  }
}
