const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('bridge', {
  info: () => ipcRenderer.invoke('bridge:info'),
  install: (server, storage) => ipcRenderer.invoke('bridge:install', { server, storage }),
  openPage: (server) => ipcRenderer.invoke('bridge:open-page', server),
  onProgress: (fn) => ipcRenderer.on('bridge:progress', (_e, p) => fn(p))
});
