import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// `npm run dev` picks a free port and passes it in PENDULUM_DEV_PORT (see scripts/dev.mjs), so
// several checkouts can run their dev apps at once. Plain `vite` uses 1420, as in tauri.conf.json.
const DEFAULT_PORT = 1420;
const port = Number(process.env.PENDULUM_DEV_PORT) || DEFAULT_PORT;

export default defineConfig({
  plugins: [react()],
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
