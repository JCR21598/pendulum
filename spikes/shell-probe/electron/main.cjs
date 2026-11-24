// Minimal Electron host for the probe: app:// protocol serving dist/, prints probe events to stdout.
const { app, BrowserWindow, ipcMain, protocol, net } = require("electron");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
protocol.registerSchemesAsPrivileged([{ scheme: "app", privileges: { standard: true, secure: true, supportFetchAPI: true } }]);
const dist = path.join(__dirname, "..", "dist");
app.whenReady().then(() => {
  protocol.handle("app", (req) => {
    const u = new URL(req.url);
    return net.fetch(pathToFileURL(path.join(dist, decodeURIComponent(u.pathname))).toString());
  });
  ipcMain.on("report", (_e, msg) => {
    process.stdout.write(`PROBE ${msg}\n`);
    if (JSON.parse(msg).kind === "done" || JSON.parse(msg).kind === "error") app.quit();
  });
  const win = new BrowserWindow({ width: 1200, height: 900,
    webPreferences: { preload: path.join(__dirname, "preload.cjs"), contextIsolation: true, sandbox: true, nodeIntegration: false } });
  win.loadURL("app://probe/index.html");
});
