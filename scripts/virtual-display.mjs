// A private display for an app that automated checks run on Linux. A Wayland app can't hide or place its
// own window, or decline focus, so there the app gets a screen that nobody sees instead.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { writeFileSync } from "node:fs";
import net from "node:net";
import { join } from "node:path";

const START_TIMEOUT_MS = 10_000;
const KEY_TYPE = Buffer.from("MIT-MAGIC-COOKIE-1");

/** An Xauthority file with this key, valid for any display, so other users of the computer can't connect. */
function xauthority(key) {
  const field = (bytes) => {
    const length = Buffer.alloc(2);
    length.writeUInt16BE(bytes.length);
    return Buffer.concat([length, bytes]);
  };
  const anyFamily = Buffer.from([0xff, 0xff]);
  const [anyAddress, anyDisplay] = [Buffer.alloc(0), Buffer.alloc(0)];
  return Buffer.concat([anyFamily, ...[anyAddress, anyDisplay, KEY_TYPE, key].map(field)]);
}

/** Connect to a display as an X11 client that does nothing, and resolve once it is accepted. */
function connect(number, key) {
  const padded = (bytes) => Buffer.concat([bytes, Buffer.alloc(-bytes.length & 3)]);
  const hello = Buffer.alloc(12);
  hello.write("l"); // little-endian
  hello.writeUInt16LE(11, 2); // protocol version
  hello.writeUInt16LE(KEY_TYPE.length, 6);
  hello.writeUInt16LE(key.length, 8);
  return new Promise((resolve, reject) => {
    const socket = net.connect(`/tmp/.X11-unix/X${number}`);
    socket.on("connect", () => socket.write(Buffer.concat([hello, padded(KEY_TYPE), padded(key)])));
    socket.on("data", (reply) => (reply[0] === 1 ? resolve(socket) : reject(new Error("The virtual display refused its key."))));
    socket.on("error", reject);
    socket.on("close", () => reject(new Error("The virtual display closed the connection.")));
  });
}

/**
 * Start a virtual display, keeping its key in `dir`. Start the app with `env` added to its environment.
 *
 * The display ends with its last connection. This script holds one until `release`, or until the script
 * ends in any way, so a display that no app got to use doesn't stay behind. Release it once the app is up.
 * Only a script killed in the moment between the display's start and that connection leaves it running.
 */
export async function startVirtualDisplay(dir) {
  const key = randomBytes(16);
  const keyFile = join(dir, "Xauthority");
  writeFileSync(keyFile, xauthority(key), { mode: 0o600 });
  const server = spawn(
    "Xvfb",
    ["-displayfd", "3", "-screen", "0", "1600x1000x24", "-nolisten", "tcp", "-auth", keyFile, "-terminate"],
    { detached: true, stdio: ["ignore", "ignore", "ignore", "pipe"] },
  );
  const number = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      server.kill();
      reject(new Error(`Xvfb did not start within ${START_TIMEOUT_MS / 1000} s.`));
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
    server.on("exit", (code) => settle(reject, new Error(`Xvfb exited during startup (${code}).`)));
    let written = "";
    server.stdio[3].on("data", (chunk) => {
      written += chunk;
      if (written.endsWith("\n")) settle(resolve, written.trim());
    });
  });
  const connection = await connect(number, key).catch((error) => {
    server.kill();
    throw error;
  });
  // The display outlives this script when the app does.
  server.stdio[3].destroy();
  server.unref();
  return {
    // No WAYLAND_DISPLAY and X11 only: otherwise GTK would pick the user's own screen.
    env: { DISPLAY: `:${number}`, XAUTHORITY: keyFile, WAYLAND_DISPLAY: undefined, GDK_BACKEND: "x11" },
    release: () => connection.destroy(),
  };
}
