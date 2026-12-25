import { monitorEventLoopDelay } from 'node:perf_hooks';
import {
  app,
  clipboard,
  crashReporter,
  dialog,
  Menu,
  MenuItem,
  shell,
  type BrowserWindow,
} from 'electron';
import type { DesktopLog } from './log';

const RECOVERY = '--opencodex-recovered=';
const RETRY_WINDOW = 60_000;

export function installRecovery(sink: DesktopLog, quitting: () => boolean) {
  const { log } = sink;
  let failing = false;
  function handle(origin: string, error: unknown) {
    if (failing) return;
    const { code, syscall } = (error ?? {}) as NodeJS.ErrnoException;
    if (
      (code === 'EPIPE' || code === 'ECONNRESET') &&
      (syscall === 'write' || syscall === 'read')
    ) {
      log('main.peerClosed', { origin, error, code, syscall });
      return;
    }
    // The embedded gateway shares this heap. Do not resume an unknown failed operation.
    failing = true;
    const now = Date.now();
    const last =
      Number(process.argv.find((arg) => arg.startsWith(RECOVERY))?.slice(RECOVERY.length)) || 0;
    const relaunch = app.isPackaged && !quitting() && now - last > RETRY_WINDOW;
    log('main.fatal', {
      origin,
      error,
      relaunch,
      uptime: process.uptime(),
      rss: process.memoryUsage.rss(),
    });
    try {
      sink.recordCrash();
    } catch {
      // Recovery must also work when the log directory cannot be written.
    }
    try {
      if (relaunch)
        app.relaunch({
          args: [
            ...process.argv.slice(1).filter((arg) => !arg.startsWith(RECOVERY)),
            `${RECOVERY}${now}`,
          ],
        });
    } finally {
      app.exit(1);
    }
  }
  process.on('uncaughtException', (error) => handle('uncaughtException', error));
  process.on('unhandledRejection', (error) => handle('unhandledRejection', error));
  crashReporter.start({ uploadToServer: false, compress: true });
  log('main.start', { ...sink.environment, crashDumps: app.getPath('crashDumps') });
  app.on('child-process-gone', (_event, { type, reason, exitCode }) => {
    log('main.child.gone', { type, reason, exitCode });
  });
  app.on('render-process-gone', (_event, contents, { reason, exitCode }) => {
    log('renderer.gone', { contentsId: contents.id, type: contents.getType(), reason, exitCode });
  });

  const lag = monitorEventLoopDelay({ resolution: 20 });
  lag.enable();
  const sample = setInterval(() => {
    const p99Ms = Math.round(lag.percentile(99) / 1e6);
    const maxMs = Math.round(lag.max / 1e6);
    lag.reset();
    const { rss, heapUsed, external } = process.memoryUsage();
    log(p99Ms > 100 || maxMs > 1000 ? 'main.lag' : 'main.health', {
      p99Ms,
      maxMs,
      rss,
      heapUsed,
      external,
      resources: process.getActiveResourcesInfo().length,
    });
  }, 60_000).unref();
  app.once('will-quit', () => {
    clearInterval(sample);
    lag.disable();
  });
  return () => failing;
}

export function addDiagnosticsMenu(sink: DesktopLog) {
  const menu = Menu.getApplicationMenu() ?? new Menu();
  let help = menu.items.find((item) => item.role === 'help' || item.label === 'Help')?.submenu;
  if (!help) {
    help = new Menu();
    menu.append(new MenuItem({ label: 'Help', role: 'help', submenu: help }));
  }
  function failed(error: unknown) {
    sink.log('main.diagnostics.error', { error });
    dialog.showErrorBox('Could not open diagnostics', sink.directory);
  }
  help.insert(
    0,
    new MenuItem({
      label: 'Show logs',
      click: () => {
        void shell
          .openPath(sink.directory)
          .then((message) => {
            if (message) failed(message);
          })
          .catch(failed);
      },
    }),
  );
  help.insert(
    1,
    new MenuItem({
      label: 'Copy diagnostics',
      click: () => {
        void sink
          .diagnostics()
          .then((text) => clipboard.writeText(text))
          .catch(failed);
      },
    }),
  );
  Menu.setApplicationMenu(menu);
}

/** Only the workspace window should offer recovery, never guests or offscreen previews. */
export function protectWindow(window: BrowserWindow, { log }: DesktopLog, quitting: () => boolean) {
  const contents = window.webContents;
  const contentsId = contents.id;
  let lastReload = 0;
  let prompting = false;
  let hung = false;
  function reload() {
    lastReload = Date.now();
    log('renderer.reload', { contentsId });
    contents.reload();
  }
  async function prompt() {
    if (prompting || quitting() || window.isDestroyed()) return;
    prompting = true;
    const crashed = contents.isCrashed();
    try {
      const { response } = await dialog.showMessageBox(window, {
        type: 'warning',
        message: crashed ? 'The window stopped unexpectedly.' : 'The window is not responding.',
        detail:
          'Reloading loses unsent drafts and unsaved edits. Running OpenCode sessions will continue.',
        buttons: ['Reload window', crashed ? 'Close window' : 'Keep waiting'],
        defaultId: crashed ? 0 : 1,
        cancelId: 1,
      });
      if (window.isDestroyed() || quitting()) return;
      if (response === 0) {
        if (hung && !contents.isCrashed()) {
          // The ensuing process-gone event performs the reload.
          lastReload = 0;
          contents.forcefullyCrashRenderer();
        } else reload();
      } else if (crashed) window.destroy();
    } catch (error) {
      log('renderer.recovery.error', { contentsId, error });
    } finally {
      prompting = false;
    }
  }
  contents.on('render-process-gone', () => {
    hung = false;
    if (quitting() || window.isDestroyed()) return;
    if (Date.now() - lastReload > RETRY_WINDOW) reload();
    else void prompt();
  });
  window.on('unresponsive', () => {
    hung = true;
    log('renderer.unresponsive', { contentsId, rss: process.memoryUsage.rss() });
    void prompt();
  });
  window.on('responsive', () => {
    hung = false;
    log('renderer.responsive', { contentsId });
  });
  contents.on('preload-error', (_event, _path, error) =>
    log('renderer.preload.error', { contentsId, error }),
  );
}
