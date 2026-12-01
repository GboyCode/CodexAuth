const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("codexAuth", {
  getState: () => ipcRenderer.invoke("state:get"),
  readyRecoveryCountdown: () => ipcRenderer.invoke("recovery-countdown:ready"),
  cancelRecoveryCountdown: () => ipcRenderer.invoke("recovery-countdown:cancel"),
  onRecoveryCountdown: (callback) => {
    const listener = (_event, state) => callback(state);
    ipcRenderer.on("recovery-countdown:changed", listener);
    return () => ipcRenderer.removeListener("recovery-countdown:changed", listener);
  },
  onStateChanged: (callback) => {
    const listener = (_event, payload) => callback(payload);
    ipcRenderer.on("state:changed", listener);
    return () => ipcRenderer.removeListener("state:changed", listener);
  },
});
