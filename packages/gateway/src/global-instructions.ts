import { mkdir, readFile, realpath, rename, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';
import { Hono } from 'hono';
import { bodyLimit } from 'hono/body-limit';
import { instructionsSchema } from '@opencodex/contracts';
import { GatewayError } from './errors';
import type { OpenCodeBackend } from './opencode';

/**
 * Instructions for every chat in every project. OpenCode already has them natively: it reads
 * the `AGENTS.md` in its global config directory into every session's system prompt (subagents,
 * app runs and other clients included) and picks up changes on the next turn. So OpenCodex only
 * edits that file; it adds no entry of its own.
 */
function file() {
  const directory =
    process.env.OPENCODE_CONFIG_DIR ||
    join(process.env.XDG_CONFIG_HOME || join(homedir(), '.config'), 'opencode');
  return join(directory, 'AGENTS.md');
}

async function local(backend: OpenCodeBackend) {
  if (!(await backend.localService()))
    throw new GatewayError(
      'Instructions for all chats can be edited only when OpenCodex uses the OpenCode service on this machine.',
      422,
    );
}

async function read(path: string) {
  try {
    return (await readFile(path, 'utf8')).trim();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return '';
    throw error;
  }
}

/** Writes through a symlinked AGENTS.md (dotfiles) rather than replacing the link. */
async function write(path: string, text: string) {
  const target = await realpath(path).catch(() => path);
  if (!text) return rm(target, { force: true });
  await mkdir(dirname(target), { recursive: true });
  const temporary = `${target}.${process.pid}.tmp`;
  await writeFile(temporary, `${text}\n`, 'utf8');
  await rename(temporary, target);
}

export function globalInstructionRoutes(backend: OpenCodeBackend) {
  const app = new Hono();
  app.get('/', async (c) => {
    await local(backend);
    const path = file();
    return c.json({ text: await read(path), path });
  });
  app.put('/', bodyLimit({ maxSize: 400_000 }), async (c) => {
    await local(backend);
    const input = instructionsSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json({ message: input.error.issues[0]?.message ?? 'Invalid instructions.' }, 400);
    const path = file();
    const text = input.data.text.trim();
    await write(path, text);
    return c.json({ text, path });
  });
  return app;
}
