// Which apps had the keyboard focus while the app under test ran, from the operating system.
import { spawn, spawnSync } from "node:child_process";

const INTERVAL_MS = 50;

/** The pid of the app that has the keyboard focus (macOS): 0 if no app has it, null if macOS didn't say. */
function frontmostPid() {
  const lsappinfo = (...args) => {
    const { status, stdout } = spawnSync("lsappinfo", args, { encoding: "utf8" });
    return status === 0 ? stdout.trim() : "";
  };
  const front = lsappinfo("front");
  if (/^\[ *NULL *\]$/.test(front)) return 0;
  const pid = front && lsappinfo("info", "-only", "pid", front).match(/^"pid"=(\d+)$/)?.[1];
  return pid ? Number(pid) : null; // also when that app quit in between
}

/** Prints the pid of the app with the keyboard focus (0 if none has it) every `INTERVAL_MS`, until killed. */
const WINDOWS_FOCUS = `
$ErrorActionPreference = 'Stop'
Add-Type -Namespace Pendulum -Name Focus -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
'@
while ($true) {
  [uint32]$owner = 0
  [void][Pendulum.Focus]::GetWindowThreadProcessId([Pendulum.Focus]::GetForegroundWindow(), [ref]$owner)
  [Console]::Out.WriteLine($owner)
  Start-Sleep -Milliseconds ${INTERVAL_MS}
}`;

/**
 * Start watching. Resolves once answers come in, or can't, with `pids` (every answer so far) and `stop`.
 * Not needed on Linux, where the app runs on a display of its own.
 */
export async function watchFocus() {
  const pids = [];
  if (process.platform === "darwin") {
    const timer = setInterval(() => {
      const pid = frontmostPid();
      if (pid !== null) pids.push(pid);
    }, INTERVAL_MS);
    return { pids, stop: () => clearInterval(timer) };
  }
  const encoded = Buffer.from(WINDOWS_FOCUS, "utf16le").toString("base64");
  const watcher = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand", encoded], {
    stdio: ["ignore", "pipe", "inherit"],
    windowsHide: true,
  });
  let buffered = "";
  await new Promise((ready) => {
    watcher.stdout.on("data", (chunk) => {
      buffered += chunk;
      const lines = buffered.split(/\r?\n/);
      buffered = lines.pop();
      for (const line of lines) if (/^\d+$/.test(line)) pids.push(Number(line));
      if (pids.length) ready();
    });
    watcher.on("error", ready);
    watcher.on("exit", ready);
  });
  return { pids, stop: () => watcher.kill() };
}
