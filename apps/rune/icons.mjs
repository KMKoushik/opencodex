// Use the same pinned Hugeicons geometry as the React client, compiled into Rune.
import { createRequire } from 'node:module';
import { buildSync } from 'esbuild';
import { writeFileSync, readdirSync, readFileSync } from 'node:fs';
import { presets } from '../web/src/features/theme/presets.ts';
import { deriveTokens } from '../web/src/features/theme/theme.ts';
import { commands, shortcutLabel } from '../web/src/features/shortcuts/commands.ts';
import { GLYPHS } from '../web/src/features/apps/app-glyphs.ts';
import { CANVAS_GLYPH_GROUPS } from '../../packages/contracts/src/canvas-glyphs.ts';
import {
  getBuiltInSpriteSheet,
  resolveBuiltInFileIconToken,
} from '../web/node_modules/@pierre/trees/dist/builtInIcons.js';
const icons = createRequire(new URL('../web/package.json', import.meta.url))(
  '@hugeicons/core-free-icons',
);
buildSync({
  entryPoints: ['../../packages/canvas/src/annotation-overlay.ts'],
  outfile: process.argv[2] + '/annotation.js',
  format: 'iife',
  globalName: 'overlay',
  minify: true,
  bundle: true,
});
const names =
  `Folder01 FolderOpen Image01 Search01 Settings01 DashboardSpeed01 CheckList GridView PencilEdit02
ArrowLeft02 ArrowRight02 ArrowLeft01 ArrowRight01 ArrowDown01 ArrowUp01 ArrowUp02 ArrowUpRight01 PanelLeft PanelLeftClose PanelRightOpen
MaximizeScreen MinimizeScreen CommentAdd01 LinkSquare02 Message01 Play Clock01 FilterHorizontal
Add01 Cancel01 PlusSign Stop Shield01 ShieldEnergy BookOpen01 TestTube01 PlusMinus LeftToRightListBullet SourceCode View TradeUp TradeDown Refresh01
FileEdit Bot BubbleChat BubbleChatQuestion DashboardSquare02 CommandLine Globe02 InformationCircle MoreHorizontal Calendar03 Archive03 User Download04
Copy01 Tick02 Inbox Pin Location01 CheckmarkCircle02 File01 Delete02 Refresh Cpu GitBranch FloppyDisk Undo02
Link01 Attachment01 Layers01 Coins01 FolderGit2 Keyboard PaintBoard Settings02 Sun03 Moon02 Computer`.split(
    /\s+/,
  );
function geometry(name, nodes) {
  if (!nodes) throw Error(`Missing icon ${name}`);
  const paths = nodes.map(([tag, values]) => {
    const attrs = Object.entries(values)
      .filter(([key]) => key !== 'key')
      .map(([key, value]) => `${key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase())}="${value}"`);
    return `<${tag} ${attrs.join(' ')}/>`;
  });
  return `pub static ${name}:rune::Icon=rune::Icon::svg("${name}",r##"<svg viewBox="0 0 24 24" fill="none">${paths.join('')}</svg>"##);`;
}
const output = names.map((name) => geometry(name, icons[name + 'Icon']));
// The pinned Pierre package exposes a resolver, but not the keys accepted by
// it. Enumerate its static filename and suffix rules once, at build time.
const treeSource = readFileSync(
  new URL('../web/node_modules/@pierre/trees/dist/builtInIcons.js', import.meta.url),
  'utf8',
);
const treeSymbols = new Map(
  [
    ...getBuiltInSpriteSheet('complete').matchAll(
      /<symbol id="file-tree-builtin-([\w-]+)" ([^>]+)>([\s\S]*?)<\/symbol>/g,
    ),
  ].map(([, key, attrs, body]) => [key, `<svg ${attrs}>${body}</svg>`]),
);
for (const [key, svg] of treeSymbols) {
  output.push(`static tree_${key}:rune::Icon=rune::Icon::svg("tree-${key}",r####"${svg}"####);`);
}
function rules(table, extension) {
  const body = treeSource.match(new RegExp(`const ${table} = \\{([\\s\\S]*?)\\n\\};`))?.[1];
  if (!body) throw Error(`Missing Pierre tree rules: ${table}`);
  const cases = [];
  for (const [, name] of body.matchAll(/^\s*"?([.\w-]+)"?:\s*"/gm)) {
    const token = extension
      ? resolveBuiltInFileIconToken('complete', '', [name])
      : resolveBuiltInFileIconToken('complete', name, []);
    if (!treeSymbols.has(token)) throw Error(`Missing file icon: ${name}`);
    cases.push(`"${name}"=>return &tree_${token},`);
  }
  if (!cases.length) throw Error(`Empty Pierre tree rules: ${table}`);
  return cases.join('\n');
}
output.push(`pub fn file(name:&str)->&'static rune::Icon{
    match name {${rules('BUILT_IN_FILE_NAME_TOKENS', false)} _=>{}}
    if let Some((_,ext))=name.rsplit_once('.') {
        match ext {${rules('BUILT_IN_FILE_EXTENSION_TOKENS', true)} _=>{}}
    }
    &tree_default
}`);
const groups = [];
for (const [group, keys] of Object.entries(CANVAS_GLYPH_GROUPS)) {
  const entries = keys.map((key) => {
    const id = 'app_' + key.replaceAll('-', '_');
    output.push(geometry(id, GLYPHS[key]));
    return `("${key}",&${id})`;
  });
  groups.push(`("${group}",&[${entries.join(',')}])`);
}
output.push(`pub const APP_GROUPS:&[(&str,&[(&str,&rune::Icon)])]=&[${groups.join(',')}];`);
const dir = new URL('../web/src/features/chat/provider-logos/', import.meta.url);
output.push("pub fn provider(id:&str)->&'static rune::Icon{match id {");
for (const file of readdirSync(dir).filter((f) => f.endsWith('.svg'))) {
  const name = file.slice(0, -4);
  const svg = readFileSync(new URL(file, dir), 'utf8');
  output.push(
    `"${name}"=>{static ICON:rune::Icon=rune::Icon::svg("provider-${name}",r####"${svg}"####);&ICON},`,
  );
}
output.push('_=>&Cpu}}');
for (const variant of ['light', 'dark']) {
  output.push(`pub const ${variant.toUpperCase()}: &[(&str,[u32;12])] = &[`);
  for (const p of presets[variant]) {
    const tokens = deriveTokens(variant, { preset: p.id });
    const colors = [
      'surface',
      'text',
      'surface-under',
      'elevated',
      'text-secondary',
      'text-tertiary',
      'success',
      'error',
      'accent',
      'user-message',
      'control',
      'warning',
    ].map((k) => tokens[k].replace('#', '0x'));
    output.push(`(${JSON.stringify(p.name)},[${colors.join(',')}]),`);
  }
  output.push('];');
}
output.push('pub const SHORTCUTS:&[(&str,&str,&str,&str,&[(char,u8)])]=&[');
for (const c of commands) {
  const bindings = c.bindings
    .filter((b) => b.mac !== false)
    .map(
      (b) =>
        `('${b.key === 'Escape' ? '\\x1b' : b.key}',${(b.mod ? 1 : 0) | (b.ctrl ? 2 : 0) | (b.shift ? 4 : 0) | (b.alt ? 8 : 0)})`,
    );
  output.push(
    `("${c.id}",${JSON.stringify(c.label)},"${c.group}","${shortcutLabel(c.id, true)}",&[${bindings.join(',')}]),`,
  );
}
output.push('];');
writeFileSync(process.argv[2] + '/icons.rs', output.join('\n'));
