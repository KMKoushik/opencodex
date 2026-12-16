// Run with Node, never Electron. Build and sign a local app without installing it.
import { execFileSync } from 'node:child_process';
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { build } from 'esbuild';

if (process.platform !== 'darwin' || Number(process.versions.node.split('.')[0]) < 24)
  throw Error('Building the macOS bundle requires macOS and Node 24 or later.');
const run = (cmd, ...args) =>
  execFileSync(cmd, args, { cwd: import.meta.dirname, stdio: 'inherit' });
const identity = process.env.RUNE_SIGN_IDENTITY || '-';
const sign = (file) => run('/usr/bin/codesign', '--force', '--sign', identity, file);
const target = join(import.meta.dirname, 'target');
const name = 'OpenCodex Rune.app';
const app = join(target, name);
run('bun', 'run', '--cwd', '../..', 'canvas');
run('cargo', 'build', '--locked', '--release', '--target-dir', target);
const stage = mkdtempSync(join(target, 'package-'));
try {
  const bundle = join(stage, name);
  const mac = join(bundle, 'Contents/MacOS');
  const assets = join(bundle, 'Contents/Resources');
  mkdirSync(mac, { recursive: true });
  mkdirSync(assets);
  run('bun', 'run', '--cwd', '../web', 'build', '--outDir', join(assets, 'remote-web'));
  cpSync(join(target, 'release/opencodex-rune'), join(mac, 'OpenCodexRune'));
  cpSync(process.execPath, join(mac, 'node'));
  cpSync(resolve(dirname(process.execPath), '../LICENSE'), join(assets, 'Node-LICENSE'));
  for (const file of ['LICENSE.md', 'NOTICE.md']) {
    cpSync(
      join(import.meta.dirname, '../web/node_modules/@pierre/trees', file),
      join(assets, `Pierre-Trees-${file}`),
    );
  }
  cpSync(join(import.meta.dirname, '../desktop/build/icon-dev.icns'), join(assets, 'AppIcon.icns'));
  const version = readFileSync(join(import.meta.dirname, 'Cargo.toml'), 'utf8').match(
    /^version = "([0-9.]+)"$/m,
  )[1];
  writeFileSync(
    join(bundle, 'Contents/Info.plist'),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>dev.opencodex.rune</string>
  <key>CFBundleName</key><string>OpenCodex Rune</string>
  <key>CFBundleDisplayName</key><string>OpenCodex Rune</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleExecutable</key><string>OpenCodexRune</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key><dict><key>NSAllowsArbitraryLoadsInWebContent</key><true/></dict>
  <key>CFBundleURLTypes</key><array><dict>
    <key>CFBundleURLName</key><string>dev.opencodex.rune.session</string>
    <key>CFBundleURLSchemes</key><array><string>opencodex</string></array>
  </dict></array>
</dict></plist>`,
  );
  await build({
    absWorkingDir: import.meta.dirname,
    entryPoints: ['gateway.mjs'],
    outfile: join(assets, 'gateway.mjs'),
    platform: 'node',
    format: 'esm',
    target: 'node24',
    bundle: true,
    legalComments: 'external',
    define: { 'process.env.WS_NO_BUFFER_UTIL': '"1"', 'process.env.WS_NO_UTF_8_VALIDATE': '"1"' },
    banner: {
      js: `import {createRequire as nodeRequire} from 'node:module'; const require=nodeRequire(import.meta.url), __filename=import.meta.filename, __dirname=import.meta.dirname;`,
    },
  });
  for (const file of ['node', 'OpenCodexRune']) {
    const binary = join(mac, file);
    const libs = execFileSync('otool', ['-L', binary], { encoding: 'utf8' })
      .trimEnd()
      .split('\n')
      .slice(1);
    for (const lib of libs)
      if (!/^\s*\/(System|usr\/lib)\//.test(lib)) throw Error(`Non-system dependency: ${lib}`);
  }
  sign(join(mac, 'node'));
  sign(bundle);
  run('/usr/bin/codesign', '--verify', '--deep', '--strict', bundle);
  rmSync(app, { force: true, recursive: true });
  renameSync(bundle, app);
  console.log(app);
} finally {
  rmSync(stage, { recursive: true, force: true });
}
