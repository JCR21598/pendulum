// A private display for an app that automated checks run on Linux. A Wayland app can't hide or place its
// own window, or decline focus, so there the app gets a screen that nobody sees instead.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const START_TIMEOUT_MS = 10_000;

/** An Xauthority file with one key, valid for any display, so other users of the computer can't connect. */
function xauthority() {
  const field = (bytes) => {
    const length = Buffer.alloc(2);
    length.writeUInt16BE(bytes.length);
    return Buffer.concat([length, bytes]);
  };
  const anyFamily = Buffer.from([0xff, 0xff]);
  const [anyAddress, anyDisplay] = [Buffer.alloc(0), Buffer.alloc(0)];
  return Buffer.concat([
    anyFamily,
    ...[anyAddress, anyDisplay, Buffer.from("MIT-MAGIC-COOKIE-1"), randomBytes(16)].map(field),
  ]);
}

/**
 * Start a virtual display, keeping its key in `dir`. Start the app with `env` added to its environment.
 * The display ends by itself once the app that used it has; call `stop` if none ever did.
 */
export async function startVirtualDisplay(dir, { command = "Xvfb" } = {}) {
  const key = join(dir, "Xauthority");
  writeFileSync(key, xauthority(), { mode: 0o600 });
  const server = spawn(
    command,
    ["-displayfd", "3", "-screen", "0", "1600x1000x24", "-nolisten", "tcp", "-auth", key, "-terminate"],
    { detached: true, stdio: ["ignore", "ignore", "ignore", "pipe"] },
  );
  const stop = () => server.kill();
  const number = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      stop();
      reject(new Error(`${command} did not start within ${START_TIMEOUT_MS / 1000} s.`));
    }, START_TIMEOUT_MS);
    const settle = (result, value) => {
      clearTimeout(timer);
      result(value);
    };
    server.on("error", (error) =>
      settle(
        reject,
        error.code === "ENOENT"
          ? new Error("Running the app in the background on Linux needs Xvfb. Install it (Debian and Ubuntu: `sudo apt install xvfb`).")
          : error,
      ),
    );
    server.on("exit", (code) => settle(reject, new Error(`${command} exited during startup (${code}).`)));
    let written = "";
    server.stdio[3].on("data", (chunk) => {
      written += chunk;
      if (written.endsWith("\n")) settle(resolve, written.trim());
    });
  });
  // The display outlives this script when the app does.
  server.stdio[3].destroy();
  server.unref();
  // No WAYLAND_DISPLAY and X11 only: otherwise GTK would pick the user's own screen.
  return { env: { DISPLAY: `:${number}`, XAUTHORITY: key, WAYLAND_DISPLAY: undefined, GDK_BACKEND: "x11" }, stop };
}
