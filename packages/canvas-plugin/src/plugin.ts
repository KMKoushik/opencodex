/**
 * OpenCode plugin installed by OpenCodex. It teaches agents to make canvases: HTML pages
 * OpenCodex shows in the chat, themed with the app, with saved data and optional server
 * code. The agent writes the files with its normal tools; these tools ask the running
 * OpenCodex gateway to create a canvas folder, and to check and screenshot one before it's
 * shown.
 *
 * The gateway installs this file verbatim into OpenCode's global plugins folder, so it must
 * stay self-contained: no static imports. Types below describe only the parts of the V2
 * plugin context this file uses.
 */

type ToolInput = Record<string, unknown>;
type Context = {
  skill: {
    transform(
      callback: (draft: {
        add(skill: {
          id: string;
          name: string;
          description: string;
          path: string;
          content: string;
        }): void;
      }) => void,
    ): Promise<unknown>;
  };
  session: {
    get(
      input: { sessionID: string },
      options?: { signal?: AbortSignal },
    ): Promise<{ parentID?: string; metadata?: Record<string, unknown> }>;
  };
  tool: {
    transform(
      callback: (editor: {
        add(tool: {
          name: string;
          description: string;
          input: Record<string, unknown>;
          options?: { codemode: boolean };
          execute: (
            input: ToolInput,
            context: { sessionID: string; signal: AbortSignal },
          ) => Promise<{ content: string }>;
        }): void;
      }) => void,
    ): Promise<unknown>;
  };
};
type Canvas = { id: string; title: string; path: string; updated: number };

/** Icon glyph names; `bun plugins` defines this from packages/contracts/src/canvas-glyphs.ts. */
declare const CANVAS_GLYPHS: readonly string[];

// Marks the skill body, so a session's context shows whether the skill loaded.
const MARKER = 'opencodex-canvas-skill';
// Direct tools, not Code Mode catalog entries. They're always offered: a tool set that changes
// mid-turn (as hiding them until the skill loaded did) makes OpenCode's Claude Agent provider
// restart Claude Code, which reports the running tool call as stopped by the user.
const OPTIONS = { codemode: false };

class CanvasError extends Error {}

const SKILL = `<!-- ${MARKER} -->
# Canvas

A canvas is a page OpenCodex links in the chat as a card; the user opens it in a side panel
(full screen on iPhone). Use one when a visual or interactive result says more than text: reports, dashboards,
comparisons, charts, audits, architecture or flow diagrams, timelines, checklists, small
tools. Prefer a canvas over a long markdown table or an ASCII diagram.

## Workflow

1. \`canvas_create({ title })\` makes a folder with a starter \`index.html\` and returns its
   path and id.
2. Write the page in \`index.html\` with your normal file tools: one self-contained HTML
   document with its own \`<style>\` and \`<script>\`. Build it from plain HTML and the kit (see
   Design), and write your own CSS for whatever the kit doesn't cover.
3. Put the data the page shows in \`data/<key>.json\` (one JSON value per file) and read it
   from \`canvas.data.<key>\`. Don't paste data into the page: the user and the app update
   values, and the page follows them.
4. \`canvas_check({ id })\` checks the canvas and renders the page the way OpenCodex shows it:
   a 728px side panel and a 390px iPhone in dark mode, the 728px panel in light, and the
   first screen of a full-width app page at 1280px. It
   saves screenshots and reports the page's height, sideways overflow, console errors, and
   design notes on patterns that make pages look generated. Read every screenshot, fix
   anything broken, cramped, misaligned or hard to read, and check again until it passes
   and looks right.
5. Put the link it gives you, \`[Title](canvas:<id>)\`, on its own line in your final reply.
   It shows as a card the user clicks to open the page. Say in a sentence or two what the
   page shows and the main finding, but don't restate its contents.

To change a canvas, edit its files (\`canvas_list\` finds it), run \`canvas_check\`, and link
it again. Open views update live.

## The page

- OpenCodex injects its theme as CSS variables on \`:root\`. They follow the user's theme and
  light/dark mode live, so build colors from them, directly or with \`color-mix()\`:
  \`--surface\` (the background behind the page), \`--elevated\` (raised surfaces),
  \`--text\`, \`--text-secondary\`, \`--text-tertiary\`, \`--border\`, \`--border-heavy\`, \`--hover\`,
  \`--primary\` and \`--on-primary\` (solid buttons), \`--accent\`, \`--success\`, \`--warning\`,
  \`--error\`, \`--code-bg\`, \`--font-sans\`, \`--font-mono\`, and the palette \`--blue\`, \`--green\`,
  \`--orange\`, \`--purple\`, \`--pink\`, \`--yellow\`, \`--red\`, \`--gray\`, with \`--chart-1\` to
  \`--chart-6\` for series. \`prefers-color-scheme\` matches too.
- OpenCodex also injects the kit stylesheet (see Design). Any rule you write wins over it.
- Scripts, styles and fonts load from public CDNs: cdn.jsdelivr.net, unpkg.com,
  cdnjs.cloudflare.com, esm.sh, and Google Fonts. Use Mermaid for diagrams when it helps.
  Nothing else is reachable: no requests to other hosts, no
  local files, no localStorage. Data comes through \`canvas\`.
- Links to web pages open in the browser; use \`#anchors\` to move within the page.
- Build markup from data with \`textContent\`, or escape values you put in \`innerHTML\`.

## Layout

- The page fills its frame: a side panel (about 500 to 900px wide), an app's own page (often
  1100 to 1600px), or an iPhone screen (390px). The body already has padding, and the frame
  scrolls the page. Leave html, body and the outermost element without a background, and add
  no outer card, border, or banner title: the panel already shows the title.
- Use a fluid width with no horizontal padding on the outermost element. Fill the width:
  don't cap or center the whole page. On wide frames use the room for side-by-side sections,
  and keep paragraphs to about 75 characters a line (the kit caps \`p\`).
- Let content set the height. Give charts fixed pixel heights. Never use \`100vh\` or
  \`height: 100%\` on html or body. Put what matters first.

## Design

A canvas is for seeing, not reading: the user should get the picture in about ten seconds
from the title, a few numbers and a visual, then open the details they care about. Keep it
calm and flat so it feels like part of OpenCodex: hierarchy from type and space, little
chrome, and color only where it means something.

### The kit

OpenCodex styles plain HTML: headings (h1 24px, h2 19px, h3 16px), paragraphs, lists,
links, \`code\`, \`pre\`, \`hr\`, unclassed \`table\` (row dividers, no frame), \`button\`, \`input\`,
\`select\`, \`details\`. Use its tokens in your own CSS so everything matches: \`--space-1\` to
\`--space-7\` (4, 8, 12, 16, 24, 32, 48px), \`--text-xs\` to \`--text-2xl\` (12, 13, 14, 16, 19,
24px), \`--radius-sm\` (6px) and \`--radius\` (10px).

Classes for the parts most pages need:

- Layout: \`oc-stack\` (vertical; gap from \`--gap\`), \`oc-row\` (wrapping row), \`oc-spread\`
  (two ends apart), \`oc-grid\` (columns at least \`--min\` wide, default 260px), \`oc-section\`
  (space between sections), \`oc-scroll\` (sideways scroll for a wide table).
- Text: \`oc-lede\` (the sentence under the title), \`oc-muted\`, \`oc-faint\`, \`oc-small\`,
  \`oc-num\` (aligned digits; right-aligned in tables), \`oc-path\` (a file path or id: small,
  monospace, faint).
- Status: \`data-tone="info|good|warn|bad|accent"\` colors \`oc-status\` (a dot and a word, the
  quiet way to mark status or severity), \`oc-badge\` (a small label, for status only), stat
  values, \`oc-callout\` and \`oc-meter\`.
- Numbers: \`oc-stats\` holding \`oc-stat\`s:
  \`<div class="oc-stat"><b>12</b><span>checks run</span></div>\`, optionally with
  \`<small data-tone="good">+3 today</small>\`.
- Rows: \`oc-list\` on a \`ul\`, \`ol\` or \`div\` separates its items with hairlines, for findings,
  events, people, files. An item holds an \`h3\` title, a line of status and location, and a
  short paragraph.
- Facts: \`<dl class="oc-kv">\` for labels and values.
- Surfaces: \`oc-card\` (the one card; a card inside a card loses its chrome) and
  \`oc-callout\` (a tinted note; one or two a page at most).
- Progress, shares and order: \`oc-meter\` (\`style="--value: 0.42"\`), \`oc-bar\` (shares of a
  whole side by side: children with \`style="--value: 3"\` and a \`data-tone\`, with an
  \`oc-legend\` line under it), \`oc-steps\` (numbered steps on an \`ol\`).
- Detail on demand: \`<details class="oc-details"><summary>one line</summary>...</details>\`
  shows a chevron and indents the detail.
- Controls: \`oc-button\` (\`data-variant="primary"\` or \`"ghost"\`), \`oc-segmented\` (a group of
  buttons; mark the chosen one \`aria-pressed="true"\`), \`oc-input\`, and \`oc-empty\` (a quiet
  "nothing here" line).

Use them where they fit and adjust them with your own CSS where needed. Build anything else
(diagrams, timelines, custom visuals) yourself with the same tokens.

### Charts

Use \`<opencodex-chart>\` for standard charts instead of hand-drawing SVG. It handles theme,
axes, resizing, a toggleable legend and values on hover, tap, drag or arrow keys. Reserve
Chart.js or D3 for unusual visuals.

\`\`\`html
<opencodex-chart id="trend" aria-label="Orders and revenue"></opencodex-chart>
<script>
  const days = canvas.get('days', []);
  document.querySelector('#trend').spec = {
    labels: days.map(d => d.date),
    series: [
      { name: 'Orders', type: 'bar', values: days.map(d => d.orders) },
      { name: 'Revenue', type: 'line', axis: 'right', format: 'usd', values: days.map(d => d.revenue) }
    ]
  };
</script>
\`\`\`

One value per label (categories or YYYY-MM-DD): a number, \`null\` for a gap, or
\`{ value: 42, estimate: true }\` for a faded bar. Series take \`type\` (line, area, bar),
\`color\` (defaults to the chart palette) and \`format\` ('usd' or a number-to-string function;
the first series on each axis formats its ticks). Bars group by default. Set \`stacked: true\`,
\`sparkline: true\`, \`legend: false\`, \`estimateLabel\` or \`height\` in pixels on the spec as needed.
Reassign \`.spec\` to update. For static markup the \`spec\` attribute accepts the same JSON.

### Principles

- Decide what the page is for before choosing its form: a verdict to read, a status to scan,
  decisions to make, or a tool to use. Lead with the answer: a short title (a phrase of at
  most about 12 words, not a paragraph) and one \`oc-lede\` sentence of one or two lines.
- Make it scannable. Show each item as one line (status, title, where) and put its long
  explanation behind \`oc-details\` or a click. Rewrite long source text into short
  sentences; never print every long field in full.
- Draw what has shape: a diagram for flows and architecture (clicking a part can filter the
  list below), bars or a chart for quantities over time or by category, \`oc-bar\` for a
  breakdown, a table for comparisons. A page of only paragraphs and lists is a document,
  not a canvas.
- One thing stands out per screen. Get hierarchy from size, weight and space rather than
  boxes and colors.
- Separate things with the lightest means that works: space, then a hairline (\`oc-list\`,
  \`hr\`), then a surface. Most sections need no box. Never put a box inside a box.
- Color carries meaning: status, severity, a series in a chart. Mark it once per item (an
  \`oc-status\` dot or a colored number) and keep the rest neutral.
- Text is at least 13px (12px only for chart labels and fine print), body 14px, in two
  weights (regular and semibold) and sentence case.
- Headings name the sections; text is short. Show real data only: leave out sections,
  numbers and filters that have nothing to say.
- Keep long lists usable: important rows first, the rest grouped or collapsed.
- Turn raw errors and ids into plain words. Show when the data was last refreshed.
- It must work at 390px as well as 728px and wider, in light and dark.

### Avoid

These make a page look generated. Don't use them unless the content really calls for it:

- Walls of text: long paragraphs one after another, every field of every item spelled out.
- A colored stripe down one side of a card, row or callout (\`border-left: 3px solid ...\`).
- Cards inside cards, a card around every section, grids of identical cards.
- Pills and badges for metadata, counts, file names or tags. Badges are for status.
- Paragraphs that open with bold labels ("**Impact:** ...", "**Fix:** ..."). Write a title and
  plain sentences, or use \`oc-kv\`.
- Monospace outside code, commands, paths and ids; rows of path chips.
- ALL-CAPS labels, small labels above headings, gradients, glows, drop shadows, emoji icons.
- Sentences inside stat tiles; numbers invented to fill a row.
- The same fact shown several ways at once (a stripe, a pill and a colored node for one
  severity).

### By kind of page

- Report or explainer: title and lede, \`oc-stats\` when numbers matter, then sections with
  h2 headings, prose, \`oc-steps\` or a diagram, tables.
- Code review or audit: the verdict, an \`oc-bar\` of findings by severity, a diagram of the
  system with each part marked by status (when there is one), then an \`oc-list\` of findings
  as one-line \`oc-details\`: severity, title and location in the summary; what happens, the
  impact and the fix inside, a sentence or two each. Add a checkbox if the user tracks them.
- Dashboard or app: an \`oc-spread\` header with the status and last refresh on one side and
  actions on the other, then \`oc-stats\`, then what needs the user's decision, then the lists
  and charts that matter.
- Diagram: label every box and arrow at 12px or more, draw with theme variables
  (\`currentColor\`, \`var(--border-heavy)\`), and give the SVG a \`viewBox\` so it scales down to
  390px. For a plain sequence, \`oc-steps\` reads better than a drawing.

## window.canvas

- \`canvas.data\` holds every value by key; \`canvas.get(key, fallback)\` reads one.
- \`canvas.set(key, value)\` or \`canvas.set(key, (current) => next)\` saves a value: the user's
  state, like checked items, notes, and choices. It's shared with you and every open view;
  you see it on your next read of \`data/<key>.json\`.
- When a value changes outside the page (you, a run, another view), the page is shown again
  with the new data. To update in place instead, keeping inputs and scroll, handle it with
  \`canvas.on('data', (key, value) => ...)\`.
- \`await canvas.call('name', ...args)\` runs an exported function of server.ts (see Apps) and
  resolves with its JSON result, or rejects with its error. \`canvas.running\` lists the
  functions running now, from any caller; \`canvas.on('running', (names) => ...)\`.
- \`canvas.open(url)\` opens a web page; \`canvas.open({ session })\` opens a chat that \`oc.run\`
  started.
- \`canvas.scheme\` is \`'light'\` or \`'dark'\`; \`canvas.on('theme', (scheme) => ...)\` is for
  drawing code that can't use CSS variables.

## The user's tasks

The user's OpenCodex task board (Today, This week, Someday, Done; each task for the user or
for an agent) can live inside a page. To show it, drop in the element; it is themed, live,
and lets the user complete tasks, add them, and start an agent on agent tasks:

\`\`\`html
<opencodex-tasks heading="Agent queue" assignee="agent" list="today,week" project="opencodex" add></opencodex-tasks>
\`\`\`

All attributes are optional: \`assignee\` (\`me\` or \`agent\`), \`list\` (\`today\`, \`week\`,
\`someday\`, \`done\`, \`open\` for the three open lists (the default), or \`all\`; comma separated),
\`project\` (a folder or folder name), \`heading\`, \`add\` (a New task field that files tasks
under the filters), \`limit\`, and \`empty\` (text when nothing matches). Prefer the element
over rebuilding a task list. For a custom view, \`canvas.tasks.list\` holds the tasks (null
while loading; \`canvas.tasks.error\` says why it can't load), \`canvas.on('tasks', (list) =>
...)\` follows changes, and \`canvas.tasks.add({ title, bucket, assignee, project })\`,
\`update(id, fields)\`, \`complete(id)\`, \`remove(id)\`, and \`start(id)\` (opens an agent chat
for the task; resolves with \`{ task, session }\`) edit it. In server.ts, \`tasks\` has the same
operations, so an app can file work for an agent: \`tasks.add({ title, notes, assignee:
'agent', project })\`.

## Apps: server.ts

A canvas becomes an app when it needs live data or actions: refresh from GitHub, triage
issues, a button that does something. Add \`server.ts\` beside \`index.html\`. Its exported async
functions run in a process OpenCodex starts, with \`@opencodex/canvas/server\` (exact types in
\`.sdk/server.d.ts\` next to the canvases):

Apps are listed in the sidebar with an icon. Give one to \`canvas_create\` (\`icon: { glyph,
color }\`) or set \`"icon"\` in \`canvas.json\`; pick the glyph for what the app does.

- \`data.get(key, fallback)\`, \`data.set(key, value)\`, \`data.update(key, fallback, fn)\`: the
  same \`data/<key>.json\` values the page reads; writes show up in open views live. \`update\`
  is safe against concurrent edits from the page.
- \`sh(command, { cwd })\` runs a shell command and returns stdout; \`sh.json<T>(command)\`
  parses it (\`gh ... --json\`). A nonzero exit throws.
- \`oc.ask(prompt, { input, schema })\`: one model call without tools for judgment (classify,
  summarize, decide). With \`schema\` it returns validated, typed JSON. Build schemas with
  \`s.object\`, \`s.string\`, \`s.number\`, \`s.integer\`, \`s.boolean\`, \`s.enum([...])\`, \`s.array\`,
  \`s.optional\`; each takes a description. \`Infer<typeof schema>\` gives the type.
- \`oc.run(prompt, { project, title, thread, permissions })\`: a full agent session with tools
  in \`project\` (an absolute folder). Waits and returns \`{ text, sessionID }\`. \`thread\`
  continues the same session on later calls (e.g. \`issue-123\`).
- Leave out \`model\` on both. The user picks the app's model in its header (until then it
  follows this chat's model). Name one (\`model: 'providerID/modelID'\`) only when the user
  asks for a specific model for that call; it then overrides the user's pick.
- \`tasks.list()\`, \`tasks.add(...)\`, \`tasks.update(id, ...)\`, \`tasks.complete(id)\`,
  \`tasks.start(id)\`: the user's task board (see The user's tasks). Start agents only when the
  user asked the app to.
- \`export const triggers: Triggers = { refresh: { every: '1d' } }\` runs a function on a
  schedule while OpenCodex is open. Only add one when the user asks for recurring work.

Put deterministic work in code (listing, filtering, diffing, skipping unchanged items, gh
commands) and use \`oc.ask\`/\`oc.run\` only where judgment is needed, so runs stay cheap. Keep
state the next run needs (what was seen, decisions) in data values. Functions take and
return JSON. server.ts can import only \`@opencodex/canvas/server\` and its own \`.ts\` files;
use \`sh\` for everything else.

In the page, \`await canvas.call('refresh')\` runs it; disable its button while
\`canvas.running.includes('refresh')\`, and show when the data was last refreshed. After
\`canvas_check\` passes, try each function with \`canvas_run\` before linking the canvas.

\`\`\`ts
// server.ts
import { data, oc, s, sh, type Triggers } from '@opencodex/canvas/server';

type Issue = { number: number; title: string; body: string; kind?: string; summary?: string };

export const triggers: Triggers = { refresh: { every: '6h' } };

const verdict = s.object({
  kind: s.enum(['bug', 'feature', 'question']),
  summary: s.string('One sentence for the dashboard'),
});

export async function refresh() {
  const issues = await sh.json<Issue[]>(
    'gh issue list -R owner/repo --json number,title,body --limit 50',
  );
  const known = await data.get<Issue[]>('issues', []);
  const fresh = issues.filter((issue) => !known.some((item) => item.number === issue.number));
  const labeled = await Promise.all(
    fresh.map(async (issue) => ({ ...issue, ...(await oc.ask('Triage this issue.', { input: issue, schema: verdict })) })),
  );
  await data.update<Issue[]>('issues', [], (current) => [...labeled, ...current]);
  await data.set('refreshed', Date.now());
  return { added: labeled.length };
}
\`\`\`

## Example page

\`\`\`html
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
</head>
<body>
<h1 id="lead"></h1>
<p class="oc-lede" id="sub"></p>
<div class="oc-stats" id="stats"></div>
<section class="oc-section">
  <h2>Failing suites</h2>
  <ul class="oc-list" id="failures"></ul>
</section>
<script>
  const suites = canvas.get('suites', []);
  const failed = suites.filter((suite) => suite.failed > 0);
  const tests = suites.reduce((sum, suite) => sum + suite.passed + suite.failed, 0);
  document.getElementById('lead').textContent = failed.length
    ? \`\${failed.length} of \${suites.length} suites are failing\`
    : \`All \${suites.length} suites pass\`;
  document.getElementById('sub').textContent =
    \`\${tests.toLocaleString()} tests in the last CI run.\`;
  const element = (tag, props) => Object.assign(document.createElement(tag), props);
  const stat = (value, label, tone) => {
    const cell = element('div', { className: 'oc-stat' });
    const number = element('b', { textContent: value });
    if (tone) number.dataset.tone = tone;
    cell.append(number, element('span', { textContent: label }));
    return cell;
  };
  document.getElementById('stats').append(
    stat(failed.reduce((sum, suite) => sum + suite.failed, 0), 'failing tests', failed.length ? 'bad' : ''),
    stat(\`\${Math.max(0, ...suites.map((suite) => suite.seconds))}s\`, 'slowest suite'),
  );
  for (const suite of failed) {
    const item = element('li');
    const status = element('span', { className: 'oc-status', textContent: \`\${suite.failed} failing\` });
    status.dataset.tone = 'bad';
    item.append(
      element('div', { className: 'oc-row' }),
      element('h3', { textContent: suite.name }),
      element('p', { className: 'oc-muted', textContent: suite.firstError }),
    );
    item.firstChild.append(status, element('span', { className: 'oc-path', textContent: suite.file }));
    document.getElementById('failures').append(item);
  }
  if (!failed.length)
    document.getElementById('failures').append(element('li', { className: 'oc-empty', textContent: 'Nothing is failing.' }));
</script>
</body>
</html>
\`\`\`
`;

/** Gateways register in ~/.opencodex/gateways; newest first, skipping ones that are gone. */
async function gateway<T>(
  path: string,
  init: RequestInit,
  signal: AbortSignal,
  timeout = 30_000,
): Promise<T> {
  const { readdir, readFile, stat } = await import('node:fs/promises');
  const { homedir } = await import('node:os');
  const { join } = await import('node:path');
  const directory = join(homedir(), '.opencodex', 'gateways');
  const names = await readdir(directory).catch(() => [] as string[]);
  const entries = await Promise.all(
    names
      .filter((name) => name.endsWith('.json'))
      .map(async (name) => {
        const file = join(directory, name);
        try {
          const [text, info] = await Promise.all([readFile(file, 'utf8'), stat(file)]);
          const url = (JSON.parse(text) as { url?: unknown }).url;
          return typeof url === 'string' ? { url, time: info.mtimeMs } : undefined;
        } catch {
          return undefined;
        }
      }),
  );
  for (const entry of entries
    .filter((item): item is { url: string; time: number } => Boolean(item))
    .sort((a, b) => b.time - a.time)) {
    let response: Response;
    try {
      response = await fetch(`${entry.url}/api${path}`, {
        ...init,
        headers: { 'Content-Type': 'application/json' },
        signal: timeout ? AbortSignal.any([signal, AbortSignal.timeout(timeout)]) : signal,
      });
    } catch (error) {
      if (signal.aborted) throw error;
      continue;
    }
    const body = (await response.json().catch(() => ({}))) as { message?: string };
    if (!response.ok)
      throw new CanvasError(body.message ?? `OpenCodex answered ${response.status}.`);
    return body as T;
  }
  throw new CanvasError(
    'OpenCodex isn’t running, so canvases can’t be created or checked. Ask the user to open OpenCodex.',
  );
}

/** Side chats keep their main chat here, like OpenCodex's side-chat plugin reads it. */
const SIDE_CHAT_KEY = 'opencodexSideChat';

const describe = (canvas: Canvas) =>
  `- ${canvas.id}: "${canvas.title}" (updated ${new Date(canvas.updated).toISOString().slice(0, 16).replace('T', ' ')}) ${canvas.path}`;

export default {
  id: 'opencodex.canvas',
  async setup(ctx: Context) {
    await ctx.skill.transform((draft) => {
      draft.add({
        id: 'canvas',
        name: 'canvas',
        description:
          'Show results as a canvas: a polished, interactive HTML page in the chat, themed with the app. Use for dashboards, metrics, charts, comparisons, reports, audits, architecture or flow diagrams, timelines, checklists, and small tools, instead of long markdown tables or ASCII diagrams. Also use it to build apps: a canvas with server code that runs on demand or on a schedule (every day, every hour) and calls the agent for judgment, for recurring work like triaging issues and PRs, monitors, and daily reports. OpenCodex apps are the way to schedule recurring work; do not use cron, launchd, or other schedulers.',
        path: new URL(import.meta.url).pathname,
        content: SKILL,
      });
    });

    const tool =
      (
        run: (
          input: ToolInput,
          context: { sessionID: string; signal: AbortSignal },
        ) => Promise<string>,
      ) =>
      async (input: ToolInput, context: { sessionID: string; signal: AbortSignal }) => {
        try {
          return { content: await run(input, context) };
        } catch (error) {
          if (error instanceof CanvasError) return { content: `Error: ${error.message}` };
          throw error;
        }
      };
    // A canvas belongs to the chat the user sees, not the subagent or side chat that made it.
    async function rootSession(sessionID: string, signal: AbortSignal) {
      let current = sessionID;
      for (let depth = 0; depth < 16; depth++) {
        const session = await ctx.session.get({ sessionID: current }, { signal });
        const marker = session.metadata?.[SIDE_CHAT_KEY] as { parentID?: unknown } | undefined;
        const parent =
          session.parentID ?? (typeof marker?.parentID === 'string' ? marker.parentID : undefined);
        if (!parent) break;
        current = parent;
      }
      return current;
    }
    const idField = { type: 'string', description: 'Canvas id from canvas_create or canvas_list.' };

    await ctx.tool.transform((editor) => {
      editor.add({
        name: 'canvas_create',
        options: OPTIONS,
        description:
          'Create a canvas folder with a starter index.html. Returns its id and the folder to write the page and data in. Load the canvas skill first: it explains the page, its theme, data, and server.ts.',
        input: {
          type: 'object',
          additionalProperties: false,
          required: ['title'],
          properties: {
            title: { type: 'string', description: 'Short title shown above it.' },
            icon: {
              type: 'object',
              additionalProperties: false,
              description: 'Icon for apps (canvases with server.ts) in the sidebar.',
              properties: {
                glyph: {
                  type: 'string',
                  enum: CANVAS_GLYPHS,
                },
                color: {
                  type: 'string',
                  enum: ['gray', 'blue', 'green', 'orange', 'pink', 'purple'],
                },
              },
            },
          },
        },
        execute: tool(async (input, context) => {
          const title = typeof input.title === 'string' ? input.title.trim() : '';
          if (!title) throw new CanvasError('Give the canvas a title.');
          const canvas = await gateway<Canvas>(
            '/canvases',
            {
              method: 'POST',
              body: JSON.stringify({
                title,
                sessionID: await rootSession(context.sessionID, context.signal),
                ...(input.icon && typeof input.icon === 'object' ? { icon: input.icon } : {}),
              }),
            },
            context.signal,
          );
          const root = canvas.path.replace(/[\\/][^\\/]+$/, '');
          return [
            `Created canvas "${canvas.title}" (id: ${canvas.id}).`,
            `Folder: ${canvas.path}`,
            `- Write the page in ${canvas.path}/index.html: one self-contained HTML document.`,
            `- Write data in ${canvas.path}/data/<key>.json and read it as canvas.data.<key>.`,
            `- For an app, server.ts goes beside it; its SDK types are in ${root}/.sdk/server.d.ts.`,
            `Then run canvas_check with id "${canvas.id}" and read its screenshots.`,
          ].join('\n');
        }),
      });
      editor.add({
        name: 'canvas_check',
        options: OPTIONS,
        description:
          'Check a canvas and render its page with its saved data as OpenCodex shows it, at chat and phone widths in dark and light. Saves screenshots to read, and reports overflow, page errors, and server.ts problems. Run after every change and fix what it reports; it gives the link to show the canvas when it passes.',
        input: {
          type: 'object',
          additionalProperties: false,
          required: ['id'],
          properties: { id: idField },
        },
        execute: tool(async (input, context) => {
          const id = typeof input.id === 'string' ? input.id : '';
          const result = await gateway<{ ok: boolean; report: string }>(
            `/canvases/${encodeURIComponent(id)}/check`,
            { method: 'POST' },
            context.signal,
            180_000,
          );
          return result.report;
        }),
      });
      editor.add({
        name: 'canvas_run',
        options: OPTIONS,
        description:
          "Run an exported function of a canvas's server.ts, as the page would, and return its result or error. Use it to test functions and to refresh an app on request.",
        input: {
          type: 'object',
          additionalProperties: false,
          required: ['id', 'name'],
          properties: {
            id: idField,
            name: { type: 'string', description: 'Exported function name.' },
            args: { type: 'array', description: 'JSON arguments.', items: {} },
          },
        },
        execute: tool(async (input, context) => {
          const id = typeof input.id === 'string' ? input.id : '';
          const name = typeof input.name === 'string' ? input.name : '';
          const result = await gateway<{ value: unknown }>(
            `/canvases/${encodeURIComponent(id)}/functions/${encodeURIComponent(name)}?source=agent`,
            {
              method: 'POST',
              body: JSON.stringify({ args: Array.isArray(input.args) ? input.args : [] }),
            },
            context.signal,
            0,
          );
          const text = JSON.stringify(result.value, null, 2) ?? 'null';
          return `${name}() returned:\n${text.length > 8000 ? `${text.slice(0, 8000)}\n…` : text}`;
        }),
      });
      editor.add({
        name: 'canvas_list',
        options: OPTIONS,
        description: 'List existing canvases, newest first, with their ids and folders.',
        input: { type: 'object', additionalProperties: false, properties: {} },
        execute: tool(async (_, context) => {
          const canvases = await gateway<Canvas[]>('/canvases', { method: 'GET' }, context.signal);
          return canvases.length
            ? canvases.slice(0, 50).map(describe).join('\n')
            : 'There are no canvases yet.';
        }),
      });
    });
  },
};
