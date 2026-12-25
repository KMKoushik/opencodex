import { app, BrowserWindow, dialog, protocol } from 'electron';
import { fileURLToPath } from 'node:url';
import { startGateway } from '@opencodex/gateway';
import { browserFileScheme, desktopChannels } from '@opencodex/contracts/desktop';
import { registerNativeHandlers } from './ipc';
import { createPreferences } from './preferences';
import { registerLinkHandlers } from './links';
import { registerBrowser } from './browser';
import { renderCanvasPreview } from './canvas-preview';
import { routeCloseTab } from './close-tab';
import { loadShellEnvironment } from './shell-env';
import { createUpdates } from './updates';
import { createLog } from './log';
import { addDiagnosticsMenu, installRecovery, protectWindow } from './recovery';

protocol.registerSchemesAsPrivileged([
  {
    scheme: browserFileScheme,
    privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true },
  },
]);

// Keep existing development preferences when replacing Electron's default display name.
const userData = app.getPath('userData');
const appName = app.isPackaged ? 'OpenCodex' : 'OpenCodex Dev';
app.setName(appName);
app.setPath('userData', userData);
let quitting = false;
const isQuitting = () => quitting;
const sink = createLog(app.getPath('logs'), app.getVersion());
const isFailing = installRecovery(sink, isQuitting);

// A packaged app may start from Finder without the shell PATH that finds `opencode`, and a
// service it starts passes that PATH on to agent tools. Probe while Electron starts up.
const shellEnvironment = app.isPackaged ? loadShellEnvironment() : Promise.resolve();

let gateway: Awaited<ReturnType<typeof startGateway>> | undefined;
let origin: string;
let restartingForUpdate = false;

async function createWindow() {
  const window = new BrowserWindow({
    title: appName,
    ...(!app.isPackaged
      ? { icon: fileURLToPath(new URL('../../build/icon-dev.png', import.meta.url)) }
      : {}),
    width: 1240,
    height: 840,
    minWidth: 760,
    minHeight: 560,
    backgroundColor: '#1a1a1d',
    ...(process.platform === 'darwin'
      ? { titleBarStyle: 'hiddenInset' as const, trafficLightPosition: { x: 16, y: 13 } }
      : {}),
    show: false,
    webPreferences: {
      preload: fileURLToPath(new URL('../preload/index.cjs', import.meta.url)),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      // Enables Chromium's built-in PDF viewer for workspace previews.
      plugins: true,
      spellcheck: true,
      // Browser panel pages; `registerBrowser` locks down every guest as it attaches.
      webviewTag: true,
      // A video's full screen fills the window instead of driving macOS full screen: on exit,
      // Electron also took a window that was already full screen out of it (Esc or the
      // player's button), which looked like the app minimizing.
      disableHtmlFullscreenWindowResize: true,
    },
  });
  registerLinkHandlers(window, new URL(origin).origin);
  protectWindow(window, sink, isQuitting);
  registerBrowser(window);
  routeCloseTab(window, window.webContents);
  window.webContents.on('will-prevent-unload', (event) => {
    // The update dialog explicitly warned about unsaved files and drafts.
    if (restartingForUpdate) event.preventDefault();
    else sink.log('renderer.unloadPrevented', { contentsId: window.webContents.id });
  });
  const sendFullscreen = (fullscreen: boolean) => {
    if (!window.webContents.isDestroyed())
      window.webContents.send(desktopChannels.fullscreenChanged, fullscreen);
  };
  window.on('enter-full-screen', () => sendFullscreen(true));
  window.on('leave-full-screen', () => sendFullscreen(false));
  window.once('ready-to-show', () => window.show());
  await window.loadURL(origin);
}

app
  .whenReady()
  .then(async () => {
    addDiagnosticsMenu(sink);
    // Packaged builds take the production icon from the bundle.
    if (!app.isPackaged && process.platform === 'darwin')
      app.dock?.setIcon(fileURLToPath(new URL('../../build/icon-dev.png', import.meta.url)));
    // Before the gateway, which offers it to paired phones.
    const updates = createUpdates(async () => {
      await gateway?.close();
      restartingForUpdate = true;
      quitting = true;
      await sink.flush();
    }, sink.log);
    if (!app.isPackaged && process.env.ELECTRON_RENDERER_URL) {
      origin = process.env.ELECTRON_RENDERER_URL;
    } else {
      await shellEnvironment;
      gateway = await startGateway({
        assets: fileURLToPath(new URL('../renderer/', import.meta.url)),
        renderer: renderCanvasPreview,
        updates,
        log: sink.log,
      });
      origin = gateway.url;
    }
    const preferences = createPreferences();
    registerNativeHandlers(new URL(origin).origin, preferences, updates);
    await createWindow();
    app.on('activate', () => {
      if (BrowserWindow.getAllWindows().length === 0)
        void createWindow().catch((error: unknown) => sink.log('renderer.open.error', { error }));
    });
  })
  .catch((error: unknown) => {
    if (quitting || isFailing()) return;
    sink.log('main.start.error', { error });
    dialog.showErrorBox(
      `${appName} could not start`,
      'The local workspace server could not be started. Please relaunch the app.',
    );
    app.quit();
  });

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') app.quit();
});

// A renderer can still veto before-quit because of unsaved edits. Closing the
// gateway there leaves a live window pointing at a dead port after cancellation.
app.on('will-quit', (event) => {
  if (quitting) return;
  event.preventDefault();
  quitting = true;
  // The gateway is app-owned. The shared OpenCode service is not.
  sink.log('main.quit');
  void Promise.resolve(gateway?.close())
    .catch((error: unknown) => sink.log('gateway.stop.error', { error }))
    .then(sink.flush)
    .then(() => app.quit());
});
