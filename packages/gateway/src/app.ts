import { Hono } from 'hono';
import type { OpenCodeClient } from '@opencode/client';
import type { z } from 'zod';
import { streamSSE } from 'hono/streaming';
import { bodyLimit } from 'hono/body-limit';
import { HTTPException } from 'hono/http-exception';
import {
  projectInputSchema,
  projectUpdateSchema,
  promptInputSchema,
  sessionActionSchema,
  sessionCreateSchema,
  sessionViewSchema,
  permissionReplySchema,
  formReplySchema,
  modelInputSchema,
  MAX_ATTACHMENTS,
  MAX_FILE_BYTES,
  MESSAGE_ANNOTATIONS_KEY,
} from '@opencodex/contracts';
import { OpenCodeBackend } from './opencode';
import { GatewayError } from './errors';
import { listFolders, resolveProject } from './project';
import { workspaceRoutes } from './workspace';
import { mcpSignInRoutes } from './mcp-sign-in';
import { terminalRoutes } from './terminals';
import { shellRoutes } from './shells';
import { imageRoutes } from './images';
import { mediaRoutes } from './media';
import { createMetadataWriter, sessionMetadataRoutes } from './session-metadata';
import { sideChatRoutes } from './side-chats';
import { sessionAccessRoutes } from './session-access';
import { attention } from './attention';
import { usageRoutes } from './usage';
import { worktreeRoutes } from './worktrees';
import { createTaskService, taskRoutes } from './tasks';
import { prepareAttachments } from './attachments';
import { resolveMentions } from './mentions';
import { searchSessions } from './session-search';
import { formatTranscript } from './transcript';
import { createReplyFormat } from './reply-format';
import { createProjectInstructions, projectInstructionRoutes } from './project-instructions';
import { globalInstructionRoutes } from './global-instructions';
import { CANVAS_ROOT, canvasRoutes, canvasRuntimeRoutes, createCanvasWatcher } from './canvases';
import { canvasPluginRoutes } from './canvas-plugin';
import { Apps } from './apps';
import { automationRoutes, describePermission } from './automations';
import { type RemoteAccess, remoteDenial, remoteRequest, remoteRoutes } from './remote';
import { Push, pushRoutes } from './push';
import { appModelUpdateSchema, canvasIconUpdateSchema } from '@opencodex/contracts/canvas';
import { playwrightRenderer, type PageRenderer } from './canvas-preview';
import { hostUpdateRoutes, type HostUpdates } from './host-updates';
import { traceRequests, type GatewayLog } from './diagnostics';

/** OpenCode's app allows this for the title model plus its fallback to the thread's model. */
const REGENERATE_TITLE_TIMEOUT = 90_000;

export function createApp(
  backend = new OpenCodeBackend(),
  shutdown = new AbortController().signal,
  options: {
    triggers?: boolean;
    remote?: RemoteAccess;
    push?: Push;
    log?: GatewayLog;
    /** Renders canvas previews; the desktop app passes Electron's. */
    renderer?: PageRenderer;
    /** The desktop app's updater, so a paired phone can update it. */
    updates?: HostUpdates;
  } = {},
) {
  const app = new Hono();
  const { log } = options;
  if (log) app.use('*', traceRequests(log));

  app.use('*', async (c, next) => {
    const remote = remoteRequest(c);
    if (remote) {
      const denied = remoteDenial(c, remote);
      if (denied) return denied;
    } else {
      const url = new URL(c.req.url);
      if (!['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname)) {
        return c.json({ message: 'This gateway accepts local requests only.' }, 403);
      }
      const origin = c.req.header('origin');
      // Canvas frames have an opaque origin; they only load (and reload) the public shell and
      // its runtime script, which carry no user data.
      const runtime = c.req.method === 'GET' && url.pathname.startsWith('/api/canvas-runtime/');
      if (
        !runtime &&
        ((origin && origin !== url.origin) || c.req.header('sec-fetch-site') === 'cross-site')
      ) {
        return c.json({ message: 'Cross-origin requests are not allowed.' }, 403);
      }
    }
    c.header('X-Content-Type-Options', 'nosniff');
    c.header('Referrer-Policy', 'no-referrer');
    c.header('Cache-Control', 'no-store');
    await next();
  });

  if (options.remote) {
    // push.json lives beside remote.json, so a gateway with a test folder never reads ~/.opencodex.
    const push = options.push ?? new Push(options.remote, backend);
    options.remote.onClaim(() => void push.refresh(shutdown));
    app.route('/api/remote', pushRoutes(push, options.remote, shutdown));
    app.route('/api/remote', remoteRoutes(options.remote));
  }
  app.get('/api/connection', async (c) => c.json(await backend.connection()));
  app.post('/api/connection', async (c) => c.json(await backend.connection(true)));
  app.route('/api/terminals', terminalRoutes(backend));
  app.route('/api/shells', shellRoutes(backend));
  app.route('/api/automations', automationRoutes(backend, shutdown));
  app.route('/api/workspace', mediaRoutes(backend, shutdown));
  app.route('/api/sessions', imageRoutes(backend, shutdown));
  const writeMetadata = createMetadataWriter(backend);
  app.route('/api/sessions', sessionMetadataRoutes(writeMetadata));
  app.route('/api', sideChatRoutes(backend, writeMetadata));
  app.route('/api/usage', usageRoutes(backend));
  app.route('/api/sessions', sessionAccessRoutes(backend));
  app.route('/api', worktreeRoutes(backend));
  const tasks = createTaskService(backend, {
    create: (signal, directory, model) =>
      backend.request(signal, (client, options) =>
        client.session.create({ location: { directory }, agent: 'build', model }, options),
      ),
    prompt: (signal, sessionID, text, model) =>
      backend.request(signal, (client, options) =>
        sendPrompt(client, sessionID, { text, model }, options),
      ),
  });
  app.route('/api/tasks', taskRoutes(backend, tasks));
  const canvasWatcher = createCanvasWatcher(CANVAS_ROOT, log);
  const apps = new Apps(backend, CANVAS_ROOT, canvasWatcher.publish, tasks, log);
  if (options.triggers) {
    const stop = apps.schedule(canvasWatcher.subscribe);
    shutdown.addEventListener('abort', () => {
      stop();
      apps.close();
    });
  } else shutdown.addEventListener('abort', () => apps.close());
  const renderer = options.renderer;
  app.route(
    '/api/canvases',
    canvasRoutes(apps, () => (renderer ? Promise.resolve(renderer) : playwrightRenderer())),
  );
  app.get('/api/apps', async (c) => c.json(await apps.list()));
  app.get('/api/apps/:id/runs', async (c) => c.json(await apps.runs(c.req.param('id'))));
  app.get('/api/apps/:id/model', async (c) => c.json(await apps.appModel(c.req.param('id'))));
  app.use('/api/apps/:id/model', bodyLimit({ maxSize: 4096 }));
  app.put('/api/apps/:id/model', async (c) => {
    const input = appModelUpdateSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Choose a model.' }, 400);
    await apps.setModel(c.req.param('id'), input.data.model);
    return c.json({ ok: true });
  });
  app.use('/api/apps/:id/icon', bodyLimit({ maxSize: 4096 }));
  app.put('/api/apps/:id/icon', async (c) => {
    const input = canvasIconUpdateSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json({ message: 'Pick an icon glyph and color from the listed options.' }, 400);
    await apps.setIcon(c.req.param('id'), input.data.icon);
    return c.json({ ok: true });
  });
  app.route('/api/canvas-runtime', canvasRuntimeRoutes());
  app.route('/api/canvas-plugin', canvasPluginRoutes(backend));
  app.get('/api/attention', async (c) => {
    const directories = [...new Set(c.req.queries('directory') ?? [])];
    if (directories.length > 32 || directories.some((item) => !item.trim() || item.length > 4096))
      return c.json({ message: 'Choose up to 32 project directories.' }, 400);
    return c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        attention(client, directories, options),
      ),
    );
  });

  app.post('/api/projects/resolve', async (c) => {
    const input = projectInputSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Enter a project directory.' }, 400);
    return c.json(await resolveProject(input.data.directory));
  });
  app.get('/api/folders', async (c) => {
    const input = projectInputSchema.safeParse({ directory: c.req.query('path') });
    if (!input.success) return c.json({ message: 'Enter a folder path.' }, 400);
    return c.json(await listFolders(input.data.directory));
  });

  app.get('/api/projects', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.project.list(undefined, options),
      ),
    ),
  );

  app.post('/api/projects', async (c) => {
    const input = projectInputSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Enter a project directory.' }, 400);
    const folder = await resolveProject(input.data.directory);
    return c.json(
      await backend.request(c.req.raw.signal, async (client, options) => {
        // Location discovery registers the project without creating a chat.
        const location = await client.location.get(
          { location: { directory: folder.directory } },
          options,
        );
        const projects = await client.project.list(undefined, options);
        const project = projects.find((item) => item.id === location.project.id);
        if (!project)
          throw new GatewayError('The project was not found after opening its folder.', 502);
        return project;
      }),
    );
  });
  app.route('/api/projects', projectInstructionRoutes());
  app.route('/api/instructions', globalInstructionRoutes(backend));
  app.route('/api/host', hostUpdateRoutes(options.updates));
  app.use('/api/projects/:id', bodyLimit({ maxSize: 2_100_000 }));
  app.patch('/api/projects/:id', async (c) => {
    const input = projectUpdateSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json(
        { message: input.error.issues[0]?.message ?? 'Invalid project settings.' },
        400,
      );
    return c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.project.update({ projectID: c.req.param('id'), ...input.data }, options),
      ),
    );
  });

  app.post('/api/sessions', async (c) => {
    const input = sessionCreateSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    return c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.session.create(
          {
            location: { directory: input.data.directory },
            agent: 'build',
            model: input.data.model,
          },
          options,
        ),
      ),
    );
  });
  app.get('/api/models', async (c) => {
    const input = projectInputSchema.safeParse({ directory: c.req.query('directory') });
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    return c.json(
      await backend.request(c.req.raw.signal, async (client, options) => {
        const location = { directory: input.data.directory };
        const includeAgents = c.req.query('agents') === '1';
        const [models, fallback, agents, providers] = await Promise.all([
          client.model.list({ location }, options),
          client.model.default({ location }, options),
          includeAgents
            ? client.agent.list({ location }, options).then((result) => result.data)
            : client.agent.get({ location, agentID: 'build' }, options).then(({ data }) => [data]),
          client.provider.list({ location }, options),
        ]);
        return {
          ...models,
          // Agent definitions contain system prompts and provider request settings.
          agents: includeAgents
            ? agents
                .filter(selectableAgent)
                .map(({ id, name, description }) => ({ id, name, description }))
            : undefined,
          providers: providers.data.map(({ id, name, canonical }) => ({ id, name, canonical })),
          defaultModel:
            (includeAgents ? agents.find((agent) => agent.id === 'build') : agents[0])?.model ??
            (fallback.data ? { id: fallback.data.id, providerID: fallback.data.providerID } : null),
        };
      }),
    );
  });
  app.get('/api/commands', async (c) => {
    const input = projectInputSchema.safeParse({ directory: c.req.query('directory') });
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    return c.json(
      await backend.request(
        c.req.raw.signal,
        async (client, options) =>
          (await client.command.list({ location: { directory: input.data.directory } }, options))
            .data,
      ),
    );
  });
  app.use('/api/sessions/:id/action', bodyLimit({ maxSize: 8192 }));
  app.post('/api/sessions/:id/action', async (c) => {
    const input = sessionActionSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Invalid session action.' }, 400);
    if (input.data.action === 'regenerate-title')
      // An empty title asks OpenCode to generate one from the thread's history, as OpenCode's
      // app and bare `/rename` do. It answers once the model has; the rename arrives as an event.
      return c.json(
        await backend.request(
          c.req.raw.signal,
          async (client, options) => {
            await client.session.update({ sessionID: c.req.param('id'), title: '' }, options);
            return null;
          },
          REGENERATE_TITLE_TIMEOUT,
        ),
      );
    return c.json(
      await backend.request(c.req.raw.signal, async (client, options) => {
        const sessionID = c.req.param('id');
        if (input.data.action === 'undo' || input.data.action === 'redo') {
          const active = await client.session.active(options);
          if (active[sessionID])
            throw new GatewayError('Stop the current response before undoing or redoing.', 409);
          if (input.data.action === 'undo')
            await client.session.revert.stage(
              { sessionID, messageID: input.data.messageID, files: true },
              options,
            );
          else await client.session.revert.clear({ sessionID }, options);
          return null;
        }
        if (input.data.action === 'fork')
          return client.session.fork({ sessionID, before: input.data.before }, options);
        if (input.data.action === 'compact') await client.session.compact({ sessionID }, options);
        if (input.data.action === 'rename')
          await client.session.update({ sessionID, title: input.data.title }, options);
        return null;
      }),
    );
  });
  app.get('/api/sessions/:id/export', async (c) => {
    const data = await backend.request(c.req.raw.signal, (client, options) =>
      client.session.export({ sessionID: c.req.param('id') }, options),
    );
    const markdown = c.req.query('format') === 'markdown';
    c.header('Content-Type', `${markdown ? 'text/markdown' : 'application/json'}; charset=utf-8`);
    return c.body(markdown ? formatTranscript(data) : JSON.stringify(data, null, 2));
  });
  const workspace = workspaceRoutes(backend);
  app.route('/api/workspace', workspace.app);
  app.route('/api/mcp/sign-in', mcpSignInRoutes(backend));
  app.get('/api/workspace/:resource', async (c) => {
    const input = projectInputSchema.safeParse({ directory: c.req.query('directory') });
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    const resource = c.req.param('resource');
    if (!['vcs', 'branches', 'mcp', 'skills'].includes(resource)) return c.notFound();
    const search = c.req.query('search')?.trim() || undefined;
    if (search && search.length > 256)
      return c.json({ message: 'Search with up to 256 characters.' }, 400);
    return c.json(
      await backend.request(c.req.raw.signal, async (client, options) => {
        const location = { directory: input.data.directory };
        if (resource === 'branches')
          return (await client.vcs.branch.list({ location, search, limit: 100 }, options)).data;
        if (resource === 'vcs') {
          const [info, files] = await Promise.all([
            client.vcs.get({ location }, options),
            client.vcs.status({ location }, options),
          ]);
          return { info: info.data, files: files.data };
        }
        if (resource === 'mcp') return (await client.mcp.list({ location }, options)).data;
        // Skill bodies can be large; this view only needs catalog metadata.
        return (await client.skill.list({ location }, options)).data.map(
          ({ id, name, description }) => ({ id, name, description }),
        );
      }),
    );
  });
  app.post('/api/sessions/:id/model', async (c) => {
    const input = modelInputSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json({ message: 'Choose a model and a supported thinking level.' }, 400);
    await backend.request(c.req.raw.signal, (client, options) =>
      client.session.switchModel(
        { sessionID: c.req.param('id'), model: input.data.model },
        options,
      ),
    );
    return c.json({ ok: true });
  });
  app.get('/api/sessions/active', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) => client.session.active(options)),
    ),
  );
  app.get('/api/sessions/:id', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.session.get({ sessionID: c.req.param('id') }, options),
      ),
    ),
  );
  // Native: deletes the thread with its subagents and history.
  app.delete('/api/sessions/:id', async (c) => {
    await backend.request(c.req.raw.signal, (client, options) =>
      client.session.remove({ sessionID: c.req.param('id') }, options),
    );
    return c.json({ ok: true });
  });
  app.use('/api/sessions/:id/view', bodyLimit({ maxSize: 1024 }));
  app.post('/api/sessions/:id/view', async (c) => {
    const input = sessionViewSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json({ message: 'Choose the observed reply to mark as read.' }, 400);
    await backend.request(c.req.raw.signal, (client, options) =>
      client.session.view({ sessionID: c.req.param('id'), idle: input.data.idle }, options),
    );
    return c.json({ ok: true });
  });
  app.get('/api/sessions/:id/messages', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.message.list(
          { sessionID: c.req.param('id'), limit: 50, cursor: c.req.query('cursor') },
          options,
        ),
      ),
    ),
  );
  app.get('/api/sessions/:id/subagents', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, async (client, options) => {
        const cursor = c.req.query('cursor');
        const parentID = c.req.param('id');
        const pageSize = 100;
        // Newest first (OpenCode's default order), so recent and running subagents lead.
        const page = await client.session.list(
          { parentID, limit: pageSize, ...(cursor ? { cursor } : {}) },
          options,
        );
        // Native cursors mark an anchor, not whether another page exists.
        // Probe only full pages, preserving OpenCode's opaque cursor unchanged.
        const next =
          page.data.length === pageSize &&
          page.cursor.next &&
          (await client.session.list({ parentID, limit: 1, cursor: page.cursor.next }, options))
            .data.length
            ? page.cursor.next
            : undefined;
        return { ...page, cursor: { ...page.cursor, next } };
      }),
    ),
  );
  app.get('/api/sessions/:id/inbox', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.session.inbox.list({ sessionID: c.req.param('id') }, options),
      ),
    ),
  );
  const ensureReplyFormat = createReplyFormat();
  const ensureProjectInstructions = createProjectInstructions();
  app.use(
    '/api/sessions/:id/prompt',
    bodyLimit({
      // Allow every valid attachment combination, including base64 expansion and JSON metadata.
      maxSize: MAX_ATTACHMENTS * (Math.ceil(MAX_FILE_BYTES / 3) * 4 + 16_384) + 2_000_000,
      onError: (c) => c.json({ message: 'Message exceeds the attachment request limit.' }, 413),
    }),
  );
  app.post('/api/sessions/:id/prompt', async (c) => {
    const input = promptInputSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json({ message: input.error.issues[0]?.message ?? 'Invalid message.' }, 400);
    return c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        sendPrompt(client, c.req.param('id'), input.data, options),
      ),
    );
  });
  function selectableAgent(agent: { hidden: boolean; mode: string }) {
    return !agent.hidden && (agent.mode === 'primary' || agent.mode === 'all');
  }

  /** Existing clients use Build; explicit selections must be primary agents at this location. */
  async function sendPrompt(
    client: OpenCodeClient,
    sessionID: string,
    input: z.infer<typeof promptInputSchema>,
    options: { signal: AbortSignal },
  ) {
    const session = await client.session.get({ sessionID }, options);
    const agent = input.agent ?? 'build';
    if (agent !== 'build') {
      const { data } = await client.agent.list({ location: session.location }, options);
      if (!data.some((item) => item.id === agent && selectableAgent(item)))
        throw new GatewayError('Choose an available primary agent.', 400);
    }
    await ensureReplyFormat(client, sessionID, options);
    await ensureProjectInstructions(client, session, options);
    const mentioned = input.mentions?.length
      ? await resolveMentions(client, session, input.mentions, options)
      : { files: [], skills: [] };
    const prompt = await prepareAttachments(client, session, input, options);
    const files = [...(prompt.files ?? []), ...mentioned.files];
    const skills = [
      ...(input.skill && !mentioned.skills.some((item) => item.id === input.skill)
        ? [{ id: input.skill }]
        : []),
      ...mentioned.skills,
    ];
    const admission = {
      text: prompt.text,
      files: files.length ? files : undefined,
      skills: skills.length ? skills : undefined,
    };
    // V2 stages undo until the next explicit send; redo clears that stage.
    if (session.revert) await client.session.revert.commit({ sessionID }, options);
    if (session.agent !== agent) await client.session.switchAgent({ sessionID, agent }, options);
    const model = input.model;
    if (
      model &&
      (session.model?.id !== model.id ||
        session.model?.providerID !== model.providerID ||
        (session.model?.variant ?? 'default') !== (model.variant ?? 'default'))
    ) {
      await client.session.switchModel({ sessionID, model }, options);
    }
    try {
      if (input.command) {
        await client.session.command({ sessionID, name: input.command, ...admission }, options);
        return null;
      }
      return await client.session.prompt(
        {
          sessionID,
          ...admission,
          // Native commands take no metadata, so expanded commands show their plain text.
          metadata: input.annotations
            ? { [MESSAGE_ANNOTATIONS_KEY]: input.annotations }
            : undefined,
        },
        options,
      );
    } catch (error) {
      // Admission explains what it rejected, such as a missing skill or unreadable file.
      if (error instanceof Error && (error as { _tag?: string })._tag === 'InvalidRequestError')
        throw new GatewayError(error.message, 400);
      throw error;
    }
  }
  app.post('/api/sessions/:id/interrupt', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        // Stopping claims the run's pending wake; `resume` lets messages sent mid-run still run.
        client.session.interrupt({ sessionID: c.req.param('id'), resume: true }, options),
      ),
    ),
  );
  // Native: moves the run's blocking shells and subagents to background jobs; no-op when none block.
  app.post('/api/sessions/:id/background', async (c) => {
    await backend.request(c.req.raw.signal, (client, options) =>
      client.session.background({ sessionID: c.req.param('id') }, options),
    );
    return c.json({ ok: true });
  });
  app.get('/api/sessions/:id/permissions', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, async (client, options) =>
        (await client.permission.list({ sessionID: c.req.param('id') }, options)).map(
          describePermission,
        ),
      ),
    ),
  );
  app.post('/api/sessions/:id/permissions/:requestID', async (c) => {
    const input = permissionReplySchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Choose a permission response.' }, 400);
    await backend.request(c.req.raw.signal, (client, options) =>
      client.permission.reply(
        {
          sessionID: c.req.param('id'),
          requestID: c.req.param('requestID'),
          decision: input.data.decision,
        },
        options,
      ),
    );
    return c.json({ ok: true });
  });
  app.get('/api/sessions/:id/forms', async (c) =>
    c.json(
      await backend.request(c.req.raw.signal, (client, options) =>
        client.session.form.list({ sessionID: c.req.param('id') }, options),
      ),
    ),
  );
  app.post('/api/sessions/:id/forms/:formID', async (c) => {
    const input = formReplySchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Check your answers.' }, 400);
    await backend.request(c.req.raw.signal, (client, options) =>
      client.session.form.reply(
        { sessionID: c.req.param('id'), formID: c.req.param('formID'), answer: input.data.answer },
        options,
      ),
    );
    return c.json({ ok: true });
  });
  app.delete('/api/sessions/:id/forms/:formID', async (c) => {
    await backend.request(c.req.raw.signal, (client, options) =>
      client.session.form.cancel(
        { sessionID: c.req.param('id'), formID: c.req.param('formID') },
        options,
      ),
    );
    return c.json({ ok: true });
  });

  app.get('/api/session-search', async (c) => {
    const search = c.req.query('search')?.trim() ?? '';
    if (search.length > 256) return c.json({ message: 'Search with up to 256 characters.' }, 400);
    return c.json(
      await searchSessions(
        backend,
        search,
        c.req.query('cursor'),
        AbortSignal.any([c.req.raw.signal, shutdown]),
      ),
    );
  });

  app.get('/api/sessions', async (c) => {
    // A project lists threads in all of its checkouts, including worktrees.
    const project = c.req.query('project');
    if (project !== undefined) {
      if (!project || project.length > 256) return c.json({ message: 'Choose a project.' }, 400);
      return c.json(await backend.sessions({ project }, c.req.query('cursor'), c.req.raw.signal));
    }
    const input = projectInputSchema.safeParse({ directory: c.req.query('directory') });
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    return c.json(
      await backend.sessions(
        { directory: input.data.directory },
        c.req.query('cursor'),
        c.req.raw.signal,
      ),
    );
  });

  let clients = 0;
  app.get('/api/events', (c) =>
    streamSSE(c, async (stream) => {
      const requestId = c.get('requestId');
      clients++;
      log?.('sse.connected', { requestId, clients });
      const disconnected = new AbortController();
      stream.onAbort(() => disconnected.abort());
      const signal = AbortSignal.any([disconnected.signal, c.req.raw.signal, shutdown]);
      const heartbeat = setInterval(() => {
        void stream.write(': keepalive\n\n').catch(() => disconnected.abort());
      }, 15_000);
      const stopCanvases = canvasWatcher.subscribe((event) => {
        void stream
          .writeSSE({ event: 'canvas', data: JSON.stringify(event) })
          .catch(() => disconnected.abort());
      });
      try {
        for await (const event of backend.events(signal)) {
          if (event.type === 'filesystem.changed' || event.type === 'vcs.branch.updated')
            workspace.invalidate();
          await stream.writeSSE({
            event: event.type === 'server.connected' ? 'ready' : 'opencode',
            data: JSON.stringify(event),
            retry: 3000,
          });
        }
        if (!signal.aborted) await stream.writeSSE({ event: 'unavailable', data: '{}' });
      } catch {
        if (!signal.aborted) await stream.writeSSE({ event: 'unavailable', data: '{}' });
      } finally {
        clients--;
        log?.('sse.disconnected', { requestId, clients, upstream: !signal.aborted });
        clearInterval(heartbeat);
        stopCanvases();
        disconnected.abort();
      }
    }),
  );

  app.all('/api/*', (c) => c.json({ message: 'Unknown API route.' }, 404));
  app.onError((error, c) => {
    if (!(error instanceof GatewayError || error instanceof HTTPException))
      log?.('gateway.handler.error', { requestId: c.get('requestId'), error });
    else if (error instanceof GatewayError && error.status >= 500)
      // The user sees a friendly message; keep the underlying cause for debugging.
      log?.('gateway.handler.error', {
        requestId: c.get('requestId'),
        message: error.message,
        error: error.cause ?? error,
      });
    return error instanceof GatewayError
      ? c.json({ message: error.message }, error.status)
      : error instanceof HTTPException
        ? c.json({ message: error.message || 'The request was rejected.' }, error.status)
        : c.json({ message: 'The gateway could not complete this request.' }, 500);
  });
  return app;
}
