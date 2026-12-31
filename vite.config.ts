import { createReadStream, readdirSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";
import { ASSET_FOLDER } from "./src/workspace/pdf/assets.ts";

// `npm run dev` picks a free port and passes it in PENDULUM_DEV_PORT (see scripts/dev.mjs), so
// several checkouts can run their dev apps at once. Plain `vite` uses 1420, as in tauri.conf.json.
const DEFAULT_PORT = 1420;
const port = Number(process.env.PENDULUM_DEV_PORT) || DEFAULT_PORT;

/**
 * The fonts, character maps and image decoders of pdf.js, with their licences, as files of the app: see
 * `src/workspace/pdf/assets.ts`. Its scripting engine and colour management, which the preview doesn't
 * use, stay out.
 */
function pdfAssets(): Plugin {
  const source = join(dirname(fileURLToPath(import.meta.resolve("pdfjs-dist/package.json"))), "/");
  const files = ["standard_fonts", "cmaps", "wasm"]
    .flatMap((folder) => readdirSync(join(source, folder)).map((name) => `${folder}/${name}`))
    .filter((file) => !/quickjs|qcms/i.test(file));
  const TYPES: Record<string, string> = { ".js": "text/javascript", ".wasm": "application/wasm" };
  return {
    name: "pdfjs-assets",
    configureServer(server) {
      server.middlewares.use(`/${ASSET_FOLDER}`, (request, response, next) => {
        const file = files.find((name) => `/${name}` === request.url?.split("?")[0]);
        if (!file) return next();
        response.setHeader("Content-Type", TYPES[/\.\w+$/.exec(basename(file))?.[0] ?? ""] ?? "application/octet-stream");
        createReadStream(join(source, file)).pipe(response);
      });
    },
    generateBundle() {
      for (const file of files) this.emitFile({ type: "asset", fileName: ASSET_FOLDER + file, source: readFileSync(join(source, file)) });
    },
  };
}

export default defineConfig({
  plugins: [react(), pdfAssets()],
  clearScreen: false,
  // Vite allows one dev server per cache folder, so a second app from the same checkout needs its own.
  cacheDir: port === DEFAULT_PORT ? "node_modules/.vite" : `node_modules/.vite/port-${port}`,
  server: {
    port,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/target/**", "**/crates/**"] },
  },
  // The app loads from local disk; pdf.js and CodeMirror make one ~1.1 MB chunk, which is fine here.
  build: { target: "es2022", chunkSizeWarningLimit: 1500 },
  worker: { format: "es" },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["src/test/setup.ts"],
  },
});
