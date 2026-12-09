// Packages the Electron probe (unsigned) into out/.
import { packager } from "@electron/packager";
const paths = await packager({
  dir: ".", name: "PendulumProbeElectron", out: process.env.OUT || "out", overwrite: true, prune: true, asar: true,
  ignore: [/^\/node_modules/, /^\/src-tauri/, /^\/out/, /^\/web/, /^\/drive\.py/, /^\/build-web\.mjs/, /^\/package-electron\.mjs/],
});
console.log(paths.join("\n"));
