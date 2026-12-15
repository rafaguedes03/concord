// Concord 1.6.0: a última versão Electron. Chega pelo auto-update do 1.5.x
// (troca do app.asar) e instala o Concord 2.0 nativo, levando o apelido e as
// preferências salvas no localStorage.
const { app, BrowserWindow, ipcMain, shell, net } = require('electron');
const path = require('path');
const fs = require('fs');
const os = require('os');
const { spawn } = require('child_process');

const DEFAULT_SERVER = '__SERVER_ADDRESS__';

if (!app.requestSingleInstanceLock()) {
  app.quit();
}

const baseUrl = (server) => {
  const s = String(server || DEFAULT_SERVER).trim().replace(/\/+$/, '');
  return /^https?:\/\//.test(s) ? s : `http://${s}`;
};

let win = null;

app.whenReady().then(() => {
  win = new BrowserWindow({
    width: 520,
    height: 380,
    resizable: false,
    maximizable: false,
    title: 'Concord',
    backgroundColor: '#0a0a12',
    autoHideMenuBar: true,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  // Mesmo lugar da página do app antigo: mesma origem, mesmo localStorage
  win.loadFile(path.join(__dirname, 'dist', 'index.html'));
});

app.on('window-all-closed', () => app.quit());

ipcMain.handle('bridge:info', () => ({
  platform: process.platform,
  defaultServer: DEFAULT_SERVER
}));

ipcMain.handle('bridge:open-page', (_event, server) => shell.openExternal(baseUrl(server)));

// Baixa o instalador do Concord 2.0 e o executa com as preferências antigas
ipcMain.handle('bridge:install', async (event, { server, storage }) => {
  if (process.platform !== 'win32') {
    throw new Error('A instalação automática é só para Windows. No Linux, baixe o concord.deb pela página.');
  }
  const tmp = os.tmpdir();
  const importPath = path.join(tmp, `concord-import-${Date.now()}.json`);
  fs.writeFileSync(importPath, JSON.stringify(storage || {}));

  const url = `${baseUrl(server)}/download/concord.exe`;
  const res = await net.fetch(`${url}?t=${Date.now()}`, { cache: 'no-store' });
  if (!res.ok) throw new Error(`o servidor respondeu ${res.status} para ${url}`);
  const total = Number(res.headers.get('content-length')) || 0;
  const reader = res.body.getReader();
  const chunks = [];
  let loaded = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(Buffer.from(value));
    loaded += value.length;
    if (total > 0) event.sender.send('bridge:progress', loaded / total);
  }
  if (!loaded) throw new Error('download vazio');

  const setup = path.join(tmp, 'concord-setup.exe');
  fs.writeFileSync(setup, Buffer.concat(chunks));
  spawn(setup, ['--server', String(server || DEFAULT_SERVER), '--import', importPath], {
    detached: true,
    stdio: 'ignore'
  }).unref();
  // O instalador fecha este app (Concord.exe) antes de trocar os arquivos
  setTimeout(() => app.quit(), 500);
  return true;
});
