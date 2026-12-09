// Spawn the same engine pass N times from Node; print per-run wall seconds.
import { spawnSync } from "node:child_process";
const [n, cwd, ...argv] = process.argv.slice(2);
for (let i = 0; i < Number(n); i++) {
  const t = process.hrtime.bigint();
  const r = spawnSync(argv[0], argv.slice(1), { cwd, stdio: "ignore" });
  if (r.status !== 0) throw new Error(`exit ${r.status}`);
  console.log((Number(process.hrtime.bigint() - t) / 1e9).toFixed(4));
}
