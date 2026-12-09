// Bundles the probe page into dist/. Assets come from ASSETS_DIR (chapter.tex, large.tex, thesis.pdf).
import { build } from "esbuild";
import { cpSync, mkdirSync, rmSync } from "node:fs";
const assets = process.env.ASSETS_DIR;
if (!assets) throw new Error("set ASSETS_DIR");
rmSync("dist", { recursive: true, force: true });
mkdirSync("dist/assets", { recursive: true });
await build({ entryPoints: ["web/probe.js"], bundle: true, format: "esm", minify: true, outfile: "dist/probe.js", target: "es2022" });
cpSync("node_modules/pdfjs-dist/build/pdf.worker.min.mjs", "dist/pdf.worker.mjs");
cpSync("web/index.html", "dist/index.html");
for (const f of ["chapter.tex", "large.tex", "thesis.pdf"]) cpSync(`${assets}/${f}`, `dist/assets/${f}`);
console.log("built dist/");
