// Use the same pinned Hugeicons geometry as the React client, compiled into Rune.
import { createRequire } from 'node:module';
import { writeFileSync, readdirSync, readFileSync } from 'node:fs';
const icons = createRequire(new URL('../web/package.json', import.meta.url))(
  '@hugeicons/core-free-icons',
);
const names =
  `Folder01 FolderOpen Search01 Settings01 DashboardSpeed01 CheckList GridView PencilEdit02
ArrowLeft02 ArrowRight02 ArrowRight01 ArrowDown01 ArrowUp02 PanelLeftClose PanelRightOpen
Add01 Cancel01 PlusSign Stop Shield01 ShieldEnergy BookOpen01 TestTube01 PlusMinus LeftToRightListBullet
FileEdit Bot BubbleChatQuestion DashboardSquare02 CommandLine Globe02 InformationCircle MoreHorizontal
Copy01 Tick02 Inbox Pin Location01 CheckmarkCircle02 File01 Delete02 Refresh Cpu GitBranch
Link01 Layers01 Coins01 FolderGit2`.split(
    /\s+/,
  );
const output = names.map((name) => {
  const nodes = icons[name + 'Icon'];
  if (!nodes) throw Error(`Missing icon ${name}`);
  const paths = nodes.map(([tag, values]) => {
    const attrs = Object.entries(values)
      .filter(([key]) => key !== 'key')
      .map(([key, value]) => `${key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase())}="${value}"`);
    return `<${tag} ${attrs.join(' ')}/>`;
  });
  return `pub static ${name}:rune::Icon=rune::Icon::svg("${name}",r##"<svg viewBox="0 0 24 24" fill="none">${paths.join('')}</svg>"##);`;
});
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
writeFileSync(process.argv[2] + '/icons.rs', output.join('\n'));
