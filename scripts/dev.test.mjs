import assert from "node:assert/strict";
import net from "node:net";
import { test } from "node:test";
import { findFreePort, isPortFree, tauriArgs } from "./dev.mjs";

/** Listen on a free port the OS picks, on `host`, and return the server and its port. */
async function occupy(host = "127.0.0.1", port = 0) {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen({ port, host }, resolve);
  });
  return { server, port: server.address().port };
}

const close = (server) => new Promise((resolve) => server.close(resolve));

test("a port someone listens on is not free, and is free again once they stop", async () => {
  const { server, port } = await occupy();
  assert.equal(await isPortFree(port, "127.0.0.1"), false);
  await close(server);
  assert.equal(await isPortFree(port, "127.0.0.1"), true);
});

test("a second dev app skips the port the first one holds", async () => {
  const { server, port } = await occupy();
  try {
    const found = await findFreePort({ first: port, count: 20, hosts: ["127.0.0.1"] });
    assert.ok(found > port, `expected a port after ${port}, got ${found}`);
  } finally {
    await close(server);
  }
});

test("a port taken on only one of the hosts is skipped", async () => {
  const { server, port } = await occupy("127.0.0.1");
  try {
    const found = await findFreePort({ first: port, count: 20, hosts: ["::1", "127.0.0.1"] });
    assert.notEqual(found, port);
  } finally {
    await close(server);
  }
});

test("it says so when every port in the range is taken", async () => {
  const { server, port } = await occupy();
  try {
    await assert.rejects(findFreePort({ first: port, count: 1, hosts: ["127.0.0.1"] }), /No free port/);
  } finally {
    await close(server);
  }
});

test("Tauri is pointed at the chosen port and keeps extra arguments", () => {
  const args = tauriArgs(1421, ["--verbose"]);
  assert.equal(args[0], "dev");
  assert.equal(args[1], "--config");
  assert.deepEqual(JSON.parse(args[2]), { build: { devUrl: "http://localhost:1421" } });
  assert.deepEqual(args.slice(3), ["--verbose"]);
});
