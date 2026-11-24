const { contextBridge, ipcRenderer } = require("electron");
contextBridge.exposeInMainWorld("probeHost", { report: (msg) => ipcRenderer.send("report", msg) });
