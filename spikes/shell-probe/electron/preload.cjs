const { contextBridge, ipcRenderer } = require("electron");
contextBridge.exposeInMainWorld("probeHost", {
  report: (msg) => ipcRenderer.send("report", msg),
  invoke: (cmd, args) => ipcRenderer.invoke(cmd, args),
});
