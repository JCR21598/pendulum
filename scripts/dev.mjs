#!/usr/bin/env node
// `npm run dev`: start `tauri dev` on the first free port from 1420, so several checkouts can run
// their dev apps side by side. The port reaches Vite through PENDULUM_DEV_PORT (see vite.config.ts)
// and Tauri through a `--config` override of `build.devUrl`. Extra arguments go to `tauri dev`.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import net from "node:net";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const FIRST_PORT = 1420;
const LAST_PORT = 65535;
// Vite listens on "localhost", which is ::1 or 127.0.0.1 depending on the machine, so both must be free.
const HOSTS = ["127.0.0.1", "::1"];

/** Whether nothing listens on `port` at `host`. A host this machine doesn't have (no IPv6) counts as free. */
export function isPortFree(port, host) {
  return new Promise((resolvePromise) => {
    const server = net.createServer();
    server.once("error", (error) => resolvePromise(error.code === "EADDRNOTAVAIL" || error.code === "EAFNOSUPPORT"));
    server.listen({ port, host, exclusive: true }, () => server.close(() => resolvePromise(true)));
  });
}

/** The first port from `first` that is free on every host. There is no cap on how many dev apps run. */
export async function findFreePort({ first = FIRST_PORT, count = LAST_PORT - first + 1, hosts = HOSTS } = {}) {
  for (let port = first; port < first + count; port++) {
    const free = await Promise.all(hosts.map((host) => isPortFree(port, host)));
    if (free.every(Boolean)) return port;
  }
  throw new Error(`No free port for the dev server between ${first} and ${first + count - 1}.`);
}

/** The arguments for the Tauri CLI that point the app at the dev server on `port`. */
export function tauriArgs(port, extra = []) {
  return ["dev", "--config", JSON.stringify({ build: { devUrl: `http://localhost:${port}` } }), ...extra];
}

async function main() {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const port = await findFreePort();
  if (port !== FIRST_PORT) console.log(`Port ${FIRST_PORT} is in use, so this dev app uses port ${port}.`);
  const cli = join(dirname(createRequire(import.meta.url).resolve("@tauri-apps/cli/package.json")), "tauri.js");
  const child = spawn(process.execPath, [cli, ...tauriArgs(port, process.argv.slice(2))], {
    cwd: root,
    stdio: "inherit",
    env: { ...process.env, PENDULUM_DEV_PORT: String(port) },
  });
  for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => child.kill(signal));
  child.on("exit", (code, signal) => (process.exitCode = code ?? (signal ? 1 : 0)));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
