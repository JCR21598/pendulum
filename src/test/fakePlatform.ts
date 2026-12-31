import type { BuildReport, BuildTrigger, ManagedTexStatus, Program, ProjectChanges, SessionEvent, ToolchainStatus, WorkspaceInfo } from "../platform/bindings";
import { type Platform, PlatformError, type ProjectPlatform } from "../platform/platform";

export const SAMPLE_SOURCE = "\\documentclass[11pt]{article}\n\\begin{document}\nHello\n\\end{document}\n";

/** Names a text the way the core names contents: equal texts, equal versions. */
export const versionOf = (text: string) => `version of ${JSON.stringify(text)}`;

/** The sample workspace as the core describes it, with any fields replaced. */
export function sampleWorkspace(overrides: Partial<WorkspaceInfo> = {}): WorkspaceInfo {
  return {
    session: 1,
    name: "Sample paper",
    location: "/projects/sample",
    mainFile: "main.tex",
    pdfFile: "main.pdf",
    builtPdf: null,
    settings: {
      mainFile: "main.tex",
      engine: "pdflatex",
      bibliography: "auto",
      mainCandidates: [],
      file: "pendulum.json",
      hasFile: false,
      writable: true,
      issues: [],
    },
    buildTrusted: false,
    readOnly: false,
    autosave: true,
    ...overrides,
  };
}

const VERSIONS: Record<Program, string> = {
  latexmk: "4.87",
  pdflatex: "3.141592653-2.6-1.40.29",
  xelatex: "3.141592653-2.6-0.999998",
  lualatex: "1.24.0",
  bibtex: "0.99e",
  biber: "2.22",
  synctex: "1.5",
};

/** A complete TeX Live 2026 install, as `toolchain.detect` reports it, minus any `missing` programs. */
export function sampleToolchain(missing: Program[] = [], overrides: Partial<ToolchainStatus> = {}): ToolchainStatus {
  return {
    distribution: { kind: "texLive", version: "2026", supported: true },
    tools: (Object.keys(VERSIONS) as Program[]).map((program) =>
      missing.includes(program)
        ? { program, state: "missing", path: null, version: null, problem: null }
        : { program, state: "ready", path: `/usr/local/texlive/2026/bin/${program}`, version: VERSIONS[program], problem: null },
    ),
    compatible: !missing.includes("latexmk"),
    isolated: true,
    managed: false,
    managedHelps: false,
    issues: [],
    ...overrides,
  };
}

/** What the core reports about a build that worked, with any fields replaced. */
export function sampleBuild(overrides: Partial<BuildReport> = {}): BuildReport {
  return { outcome: "succeeded", mainFile: "main.tex", message: null, diagnostics: [], built: { build: 1 }, missingFiles: [], elapsedMs: 1200, ...overrides };
}

/** Pendulum's own TeX Live on a computer where it isn't installed, with any fields replaced. */
export function sampleTex(overrides: Partial<ManagedTexStatus> = {}): ManagedTexStatus {
  return {
    available: true,
    offer: { release: "2025", downloadBytes: 227e6, diskBytes: 450e6, keptBytes: 0 },
    installed: null,
    work: null,
    busyElsewhere: false,
    problem: null,
    finished: null,
    ...overrides,
  };
}

const unsupported = async (): Promise<never> => {
  throw new PlatformError("forbidden", "Not supported by this fake; use fakeProject.");
};

/** A platform with a single project, whose commands are right on it: it is the same in every session. */
export type FakePlatform = Platform &
  ProjectPlatform & {
    /** What `detectToolchain` finds, or fails with. It reports that as an event, as the core does. */
    checkToolchain(): Promise<ToolchainStatus>;
    /** What `startBuild` comes to, or fails with. It reports that as an event, as the core does. */
    build(trigger: BuildTrigger): Promise<BuildReport>;
    /** Say that files changed, as the core does once it watches the project. */
    filesChanged(changes: Partial<ProjectChanges>): void;
  };

/** An in-memory platform for component tests. Override any method to simulate failures. */
export function fakePlatform(overrides: Partial<FakePlatform> = {}): FakePlatform {
  const listeners = new Set<(event: SessionEvent) => void>();
  const send = (task: number, event: SessionEvent["event"]) => {
    for (const listener of [...listeners]) listener({ session: 1, task, event });
  };
  let watch: number | null = null;
  /** The build under way: only that one is heard of. */
  let building: number | null = null;
  const fake: FakePlatform = {
    project: () => fake,
    readInfo: () => fake.openWorkspace(),
    diagnostics: "off",
    qa: false,
    openWorkspace: async () => sampleWorkspace(),
    readText: async (path) => {
      if (path !== "main.tex") throw new PlatformError("notFound", `${path} does not exist`);
      return { path, text: SAMPLE_SOURCE, version: versionOf(SAMPLE_SOURCE) };
    },
    writeText: async (_path, text) => versionOf(text),
    writeCopy: unsupported,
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
    putBack: unsupported,
    listRecovery: async () => ({ edits: [], stranded: [] }),
    readRecovery: unsupported,
    writeRecovery: async () => {},
    discardRecovery: async () => {},
    chooseProject: async () => null,
    recentProjects: async () => [],
    openRecentProject: unsupported,
    forgetRecentProject: async () => [],
    readTex: async () => sampleTex(),
    installTex: unsupported,
    findTexPackages: async () => [],
    addTexPackages: unsupported,
    cancelTex: unsupported,
    removeTex: unsupported,
    claimProject: () => fake.openWorkspace(),
    updateSettings: unsupported,
    setBuildTrust: unsupported,
    filesChanged: (changes) => {
      if (watch !== null) send(watch, { kind: "files.changed", data: { paths: [], all: false, shared: false, ...changes } });
    },
    watchFiles: async (task) => {
      watch = task;
      queueMicrotask(() => fake.filesChanged({ all: true, shared: true }));
    },
    checkToolchain: async () => sampleToolchain(),
    detectToolchain: async (task) => {
      fake.checkToolchain().then(
        (status) => send(task, { kind: "toolchain.detected", data: status }),
        (error: unknown) => send(task, { kind: "toolchain.failed", data: { code: "io", message: String(error) } }),
      );
    },
    build: async () => sampleBuild(),
    startBuild: async (task, trigger) => {
      building = task;
      const tell = (event: SessionEvent["event"]) => {
        if (building !== task) return;
        building = null;
        send(task, event);
      };
      send(task, { kind: "build.started", data: { mainFile: "main.tex" } });
      fake.build(trigger).then(
        (report) => tell({ kind: "build.finished", data: report }),
        (error: unknown) => tell({ kind: "build.failed", data: { code: "processFailed", message: String(error) } }),
      );
    },
    cancelBuild: async (task) => {
      if (building === task) building = null;
    },
    readBuiltPdf: async (build) => new TextEncoder().encode(`%PDF-1.7 build ${build}\n%%EOF`),
    readBuildLog: async () => ({ log: 1, text: "This is pdfTeX", next: null }),
    onEvent: (handler) => {
      listeners.add(handler);
      return () => void listeners.delete(handler);
    },
    onCloseRequested: () => () => {},
    confirmClose: async () => {},
    reportDiagnostics: async () => {},
    qaReply: async () => {},
    ...overrides,
  };
  return fake;
}
