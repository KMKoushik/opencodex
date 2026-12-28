import {
  ClientError,
  type AutomationInfo,
  type AutomationTrigger,
  type OpenCodeClient,
  type SessionMessageInfo,
} from '@opencode/client';
import type {
  AutomationRow,
  AutomationRun,
  AutomationSummary,
  PermissionRequest,
} from '@opencodex/contracts';
import { Hono } from 'hono';
import { bodyLimit } from 'hono/body-limit';
import { z } from 'zod';
import { GatewayError } from './errors';
import type { OpenCodeBackend } from './opencode';

const text = z.string().min(1);
const tz = text.optional();
const trigger = z.discriminatedUnion('type', [
  z.object({ type: z.literal('at'), at: text, tz }),
  z.object({ type: z.literal('every'), every: text, tz }),
  z.object({ type: z.literal('cron'), cron: text, tz }),
  z.object({
    type: z.literal('event'),
    server: text,
    event: text,
    args: z.record(text, z.json()).optional(),
  }),
]);
const update = z
  .strictObject({
    name: text.optional(),
    trigger: trigger.optional(),
    action: z
      .discriminatedUnion('type', [
        z.strictObject({
          type: z.literal('prompt'),
          prompt: text,
          to: z
            .union([
              z.strictObject({ session: text }),
              z.strictObject({ subagent: text, model: text.optional() }),
            ])
            .optional(),
        }),
        z.strictObject({ type: z.literal('code'), code: text, args: z.json().optional() }),
        z.strictObject({ type: z.literal('shell'), command: text }),
      ])
      .optional(),
    expires: text.or(z.literal(false)).optional(),
  })
  .refine((value) => Object.keys(value).length > 0);

// Describe only regular five-field schedules. Keep more complex expressions verbatim;
// OpenCode is the sole authority for interpreting and executing them.
const weekdays = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
function cronLabel(cron: string) {
  const fields = cron.trim().split(/\s+/);
  if (fields.length !== 5 || fields[3] !== '*') return cron;
  const [minute, hour, day, , week] = fields as [string, string, string, string, string];
  if (week === '*' && day === '*') {
    const step = /^\*\/(\d+)$/.exec(minute);
    if (hour === '*' && step && 60 % Number(step[1]) === 0) return `Every ${step[1]} minutes`;
    if (/^\d+$/.test(minute)) {
      const suffix = `at :${minute.padStart(2, '0')}`;
      if (hour === '*') return `Every hour ${suffix}`;
      const hours = /^\*\/(\d+)$/.exec(hour);
      if (hours && 24 % Number(hours[1]) === 0) return `Every ${hours[1]} hours ${suffix}`;
    }
  }
  if (!/^\d+$/.test(minute) || !/^\d+$/.test(hour)) return cron;
  const time = `${Number(hour) % 12 || 12}:${minute.padStart(2, '0')} ${Number(hour) < 12 ? 'AM' : 'PM'}`;
  if (week === '*' && /^\d+$/.test(day)) return `Day ${day} of every month at ${time}`;
  if (day !== '*') return cron;
  if (week === '*') return `Every day at ${time}`;
  if (week === '1-5' || week === '1,2,3,4,5') return `Weekdays at ${time}`;
  if (week === '0,6' || week === '6,0' || week === '6,7') return `Weekends at ${time}`;
  if (!/^[0-7](,[0-7])*$/.test(week)) return cron;
  const days = week.split(',').map((n) => weekdays[Number(n) % 7]!);
  return `Every ${new Intl.ListFormat('en').format(days)} at ${time}`;
}

function schedule(t: AutomationTrigger, zone?: string) {
  switch (t.type) {
    case 'event':
      return `${t.event} from ${t.server}`;
    case 'every':
      return `Every ${t.every.replace(/^1 /, '')}`;
    case 'at': {
      // A zone-less wall time belongs to the automation, never to the gateway host.
      if (/(Z|[+-]\d\d:\d\d)$/.test(t.at)) {
        try {
          return (
            'Once, ' +
            new Date(t.at).toLocaleString('en-US', {
              timeZone: zone ?? t.tz ?? 'UTC',
              dateStyle: 'medium',
              timeStyle: 'short',
            })
          );
        } catch {
          return t.at;
        }
      }
      return `Once, ${t.at.replace('T', ' ')}`;
    }
    case 'cron':
      return cronLabel(t.cron);
  }
}

export function isAutomationPermission({ metadata }: PermissionRequest) {
  return Boolean(metadata?.automation || metadata?.unattended === true);
}

export function describePermission(request: PermissionRequest): PermissionRequest {
  const meta = request.metadata;
  if (!meta || !isAutomationPermission(request)) return request;
  const job =
    typeof meta.automation === 'object' && !Array.isArray(meta.automation)
      ? meta.automation
      : undefined;
  const when = trigger.safeParse(meta.trigger ?? job?.trigger);
  const zone = when.success && 'tz' in when.data ? when.data.tz : undefined;
  const args = when.success && when.data.type === 'event' ? when.data.args : undefined;
  const tools = meta.tools ?? job?.tools;
  return {
    ...request,
    automation: {
      name:
        typeof meta.automation === 'string'
          ? meta.automation
          : String(job?.name ?? meta.name ?? request.action),
      schedule: when.success
        ? [
            schedule(when.data, zone),
            zone,
            args && Object.keys(args).length ? JSON.stringify(args) : undefined,
          ]
            .filter(Boolean)
            .join(' · ')
        : undefined,
      body: ['command', 'code', 'prompt']
        .map((key) => meta[key] ?? job?.[key])
        .filter((value) => typeof value === 'string')
        .join('\n'),
      tools: Array.isArray(tools) ? tools.filter((value) => typeof value === 'string') : [],
    },
  };
}

function summary(info: AutomationInfo): AutomationSummary {
  const { id, name, status, running, nextDueAt, tz, lastOutcome } = info;
  return {
    id,
    name,
    status,
    running,
    nextDueAt,
    lastOutcome,
    schedule: schedule(info.trigger, tz),
  };
}

function detail(info: AutomationInfo) {
  const result = { ...info, schedule: schedule(info.trigger, info.tz) };
  delete result.state;
  return result;
}

function row(info: AutomationInfo, search: string): AutomationRow {
  const { directory, sessionID, action, trigger, tz, lastRunAt, runCount, expires, time } = info;
  const to = action.type === 'prompt' ? action.to : undefined;
  const body =
    action.type === 'prompt'
      ? action.prompt
      : action.type === 'code'
        ? action.code
        : action.command;
  return {
    ...summary(info),
    directory,
    sessionID,
    tz,
    lastRunAt,
    runCount,
    expires,
    time,
    kind: action.type,
    target: to?.session,
    subagent: to?.subagent,
    trigger: trigger.type === 'event' ? { ...trigger, args: undefined } : trigger,
    matchesBody: search ? body.toLowerCase().includes(search) : undefined,
  };
}

// One newest-first page. An idle marker describes the chat turn, not the scheduler.
// Never carry it past an intervening prompt or attribute a shared turn to one job.
export function recentRuns(messages: SessionMessageInfo[], id: string) {
  const runs: AutomationRun[] = [];
  let idle: Extract<SessionMessageInfo, { type: 'idle' }> | undefined;
  for (const message of messages) {
    if (message.type === 'idle') idle = message;
    if (message.type !== 'synthetic' && message.type !== 'user') continue;
    const marker = message.metadata?.automation;
    if (
      marker &&
      typeof marker === 'object' &&
      !Array.isArray(marker) &&
      marker.id === id &&
      typeof marker.run === 'number'
    ) {
      const started = message.time.created;
      runs.push({
        messageID: message.id,
        run: marker.run,
        started,
        dueAt: typeof marker.dueAt === 'number' ? marker.dueAt : undefined,
        late: marker.late === true,
        manual: marker.trigger === 'manual',
        outcome: idle?.outcome,
        duration: idle && idle.time.created - started,
      });
      if (runs.length === 10) break;
    }
    idle = undefined;
  }
  return runs;
}

type Native = OpenCodeClient['experimental']['automation'];
type Options = { signal: AbortSignal };

export function automationRoutes(backend: OpenCodeBackend, shutdown: AbortSignal) {
  const routes = new Hono();
  const request = <T>(
    signal: AbortSignal,
    operation: (native: Native, options: Options) => Promise<T>,
    timeout?: number,
  ) =>
    backend.request(
      signal,
      async (client, options) => {
        try {
          return await operation(client.experimental.automation, options);
        } catch (error) {
          if (!(error instanceof Error)) throw error;
          if (error.name === 'AutomationNotFoundError')
            throw new GatewayError('This automation no longer exists.', 404);
          if (error.name === 'ForbiddenError') throw new GatewayError(error.message, 403);
          if (error.name === 'InvalidRequestError') throw new GatewayError(error.message, 400);
          if (error.name === 'SessionNotFoundError')
            throw new GatewayError('The creating session no longer exists.', 404);
          if (error instanceof ClientError && error.reason === 'Transport')
            throw new GatewayError('Lost connection to OpenCode. Refresh before retrying.', 503);
          if (
            error.name === 'NotFoundError' ||
            (error instanceof ClientError &&
              (error.reason === 'UnsupportedContentType' ||
                [404, 405].includes((error.cause as { status?: number })?.status ?? 0)))
          )
            throw new GatewayError(
              'This OpenCode version does not support this automation operation. Update OpenCode to continue.',
              422,
            );
          throw error;
        }
      },
      timeout,
    );

  // Subscribers can disconnect independently. Only share outstanding reads, never
  // snapshots, and detach pre-mutation reads before another client can join them.
  const pending = new Map<string, Promise<unknown>>();
  function read<T>(key: string, operation: (native: Native, options: Options) => Promise<T>) {
    const existing = pending.get(key);
    if (existing) return existing as Promise<T>;
    const result = request(shutdown, operation, 15_000).finally(() => {
      if (pending.get(key) === result) pending.delete(key);
    });
    pending.set(key, result);
    return result;
  }
  routes.get('/', async (c) => {
    const sessionID = c.req.query('sessionID');
    if (sessionID)
      return c.json(
        await read(`session:${sessionID}`, async (api, options) =>
          (await api.list({ sessionID }, options))
            .filter((item) => item.status !== 'done')
            .map(summary),
        ),
      );
    // Keep action bodies, arguments, output and private script state off the list wire.
    const search = c.req.query('search')?.trim().toLowerCase() ?? '';
    const items = await read('', (api, options) => api.list(undefined, options));
    return c.json(items.map((item) => row(item, search)));
  });
  // Use OpenCode's default location when no project is open yet.
  routes.get('/draft', async (c) => {
    const directory = c.req.query('directory');
    const result = await backend.request(c.req.raw.signal, (client, options) =>
      client.command.list(directory ? { location: { directory } } : undefined, options),
    );
    return c.json({
      directory: result.data.some((command) => command.name === 'automation')
        ? result.location.directory
        : null,
    });
  });
  routes.use('/:id/*', async (c, next) => {
    if (!/^aut_[\w-]+$/.test(c.req.param('id')))
      throw new GatewayError('Invalid automation ID.', 400);
    try {
      await next();
    } finally {
      if (c.req.method !== 'GET') {
        pending.clear();
      }
    }
  });
  routes.get('/:id', async (c) => {
    const automationID = c.req.param('id');
    return c.json(
      await read(automationID, async (api, options) =>
        detail(await api.get({ automationID }, options)),
      ),
    );
  });
  routes.get('/:id/runs', async (c) => {
    const sessionID = c.req.query('sessionID');
    if (!sessionID || !/^ses_[\w-]+$/.test(sessionID)) throw new GatewayError('Invalid chat.', 400);
    const page = await backend.request(c.req.raw.signal, (client, options) =>
      client.message.list({ sessionID, limit: 40, order: 'desc' }, options),
    );
    return c.json(recentRuns(page.data, c.req.param('id')));
  });
  for (const action of ['pause', 'resume', 'run'] as const)
    routes.post(`/:id/${action}`, async (c) =>
      c.json(
        detail(
          await request(
            c.req.raw.signal,
            (api, options) => api[action]({ automationID: c.req.param('id') }, options),
            action === 'run' ? 600_000 : undefined,
          ),
        ),
      ),
    );
  routes.patch('/:id', bodyLimit({ maxSize: 512 * 1024 }), async (c) => {
    const input = update.safeParse(await c.req.json().catch(() => null));
    if (!input.success) throw new GatewayError('Invalid automation changes.', 400);
    return c.json(
      detail(
        await request(c.req.raw.signal, (api, options) =>
          api.update({ ...input.data, automationID: c.req.param('id') }, options),
        ),
      ),
    );
  });
  routes.delete('/:id', async (c) => {
    await request(c.req.raw.signal, (api, options) =>
      api.delete({ automationID: c.req.param('id') }, options),
    );
    return c.json({ ok: true });
  });
  return routes;
}
