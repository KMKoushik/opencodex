import { Worker, type MessagePort } from 'node:worker_threads';
import type { DatabaseSync } from 'node:sqlite';
import { z } from 'zod';
import {
  isAppSession,
  sessionSummary,
  sideChatParent,
  type SessionPage,
} from '@opencodex/contracts';
import type { OpenCodeBackend } from './opencode';
import { opencodeDatabases } from './opencode-databases';
import { GatewayError } from './errors';

const anchorSchema = z.object({
  query: z.string().max(256),
  rank: z.union([z.literal(0), z.literal(1)]),
  created: z.number().nonnegative(),
  id: z.string().min(1).max(256),
});
type Anchor = z.infer<typeof anchorSchema>;
type Match = { id: string; created: number; rank: 0 | 1; excerpt?: string };
type SearchInput = {
  paths: string[];
  query: string;
  anchor?: Anchor;
  sample: { id: string; created: number };
};
let activeSearches = 0;

export async function searchSessions(
  backend: OpenCodeBackend,
  query: string,
  cursor: string | undefined,
  signal: AbortSignal,
): Promise<SessionPage> {
  if (!query) return backend.sessions({}, cursor, signal);
  if (!(await backend.localService()))
    return {
      ...(await backend.sessions({}, cursor, signal, query)),
      searchNotice: 'Searching titles only. Message search requires a local OpenCode service.',
    };
  let anchor: Anchor | undefined;
  if (cursor) {
    try {
      if (cursor.length > 2048) throw new Error('Invalid cursor');
      anchor = anchorSchema.parse(JSON.parse(Buffer.from(cursor, 'base64url').toString()));
      if (anchor.query !== query) throw new Error('Different query');
    } catch {
      throw new GatewayError('This search page has expired. Search again.', 400);
    }
  }
  // A rare word scans every message once: a few seconds on a multi-GB history.
  signal = AbortSignal.any([signal, AbortSignal.timeout(20_000)]);
  // Match the local database to a session from the connected service, not an old release channel.
  const sample = await backend.request(signal, (client, options) =>
    client.session.list({ parentID: null, limit: 1, order: 'desc' }, options),
  );
  const session = sample.data[0];
  if (!session) return { sessions: [], nextCursor: null };
  const matches = await readSearchPage(
    {
      paths: await opencodeDatabases(),
      query,
      anchor,
      sample: { id: session.id, created: session.time.created },
    },
    signal,
  );
  const page = matches.slice(0, 50);
  // Native records remain authoritative. Only hydrate this page, with bounded concurrency.
  const sessions: SessionPage['sessions'] = [];
  for (let start = 0; start < page.length; start += 5) {
    signal.throwIfAborted();
    const batch = await Promise.all(
      page.slice(start, start + 5).map(async (match) => {
        const info = await backend.request(signal, (client, options) =>
          client.session.get({ sessionID: match.id }, options),
        );
        if (info.parentID || sideChatParent(info) || isAppSession(info)) return [];
        return [
          {
            ...sessionSummary(info),
            ...(match.excerpt ? { match: { excerpt: match.excerpt } } : {}),
          },
        ];
      }),
    );
    sessions.push(...batch.flat());
  }
  const last = page.at(-1);
  return {
    sessions,
    nextCursor:
      matches.length > 50 && last
        ? Buffer.from(
            JSON.stringify({ query, rank: last.rank, created: last.created, id: last.id }),
          ).toString('base64url')
        : null,
  };
}

/** Synchronous SQLite scans must never block Electron main or the gateway's event stream. */
export function readSearchPage(input: SearchInput, signal: AbortSignal): Promise<Match[]> {
  signal.throwIfAborted();
  if (activeSearches >= 2) throw new GatewayError('Message search is busy. Please retry.', 503);
  const worker = new Worker(
    `
    const { workerData, parentPort } = require('node:worker_threads');
    const { DatabaseSync } = require('node:sqlite');
    (${searchWorker.toString()})(workerData, parentPort, DatabaseSync);
  `,
    { eval: true, workerData: input, execArgv: [] },
  );
  activeSearches++;
  return new Promise((resolve, reject) => {
    let settled = false;
    const finish = (error?: Error, result?: Match[]) => {
      if (settled) return;
      settled = true;
      signal.removeEventListener('abort', abort);
      // A native SQLite call may finish before V8 can terminate; keep its slot until exit.
      void worker.terminate().finally(() => activeSearches--);
      if (error) reject(error);
      else resolve(result!);
    };
    const abort = () => finish(new GatewayError('Search cancelled. Please try again.', 503));
    signal.addEventListener('abort', abort, { once: true });
    worker.once('message', (result: Match[]) => finish(undefined, result));
    worker.once('error', (cause) =>
      finish(
        Object.assign(
          new GatewayError(
            'Could not search local messages. Check your OpenCode database and retry.',
            502,
          ),
          { cause },
        ),
      ),
    );
    worker.once('exit', () =>
      finish(new GatewayError('Message search stopped. Please retry.', 502)),
    );
    if (signal.aborted) abort();
  });
}

// Self-contained so it works in both the source gateway and Electron's bundled main process.
function searchWorker(input: SearchInput, parentPort: MessagePort, Database: typeof DatabaseSync) {
  const { paths, query, anchor, sample } = input;
  let database: InstanceType<typeof DatabaseSync> | undefined;
  // OpenCode 2.6 moved sessions to `session_v2`; the old `session` table stays behind, frozen.
  let table = 'session';
  const tried: string[] = [];
  for (const path of paths) {
    try {
      const candidate = new Database(path, { readOnly: true, timeout: 1000 });
      try {
        for (const name of ['session_v2', 'session']) {
          const exists = candidate
            .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?")
            .get(name);
          if (!exists) continue;
          const found = candidate
            .prepare(`SELECT time_created FROM ${name} WHERE id = ?`)
            .get(sample.id);
          if (found?.time_created === sample.created) {
            database = candidate;
            table = name;
            break;
          }
        }
        if (database !== candidate) tried.push(`${path}: no matching session`);
      } finally {
        if (database !== candidate) candidate.close();
      }
      if (database) break;
    } catch (error) {
      // Other release channels may not contain this service's session/schema.
      tried.push(`${path}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  if (!database)
    throw new Error(
      `No database holds the connected service's session ${sample.id}. Tried ${tried.join('; ') || 'nothing'}`,
    );
  try {
    database.exec('BEGIN');
    const root = `s.parent_id IS NULL
      AND json_extract(s.metadata, '$.opencodexSideChat.parentID') IS NULL`;
    const after = anchor
      ? 'AND (s.time_created < $created OR (s.time_created = $created AND s.id < $id))'
      : '';
    const parameters = { query, ...(anchor ? { created: anchor.created, id: anchor.id } : {}) };
    const rows: Match[] = [];
    if (!anchor || anchor.rank === 0) {
      rows.push(
        ...(database
          .prepare(
            `
        SELECT s.id, s.time_created AS created, 0 AS rank FROM ${table} s
        WHERE ${root} AND instr(lower(coalesce(s.title, '')), lower($query)) > 0 ${after}
        ORDER BY s.time_created DESC, s.id DESC LIMIT 51
      `,
          )
          .all(parameters) as Match[]),
      );
    }
    if (rows.length < 51) {
      // A cheap raw-JSON prefilter skips the JSON parsing of almost every message. JSON escapes
      // quotes, backslashes and control characters, so those queries go without it.
      const like =
        JSON.stringify(query) !== `"${query}"`
          ? '%'
          : `%${query.replace(/[%_]/g, (c) => `\\${c}`)}%`;
      const userText = `SELECT json_extract(m.data, '$.text') AS text
        FROM session_message m WHERE m.session_id = o.id AND m.type = 'user'
          AND m.data LIKE $like ESCAPE '\\'`;
      const assistantText = `SELECT json_extract(c.value, '$.text') AS text
        FROM session_message m, json_each(m.data, '$.content') c
        WHERE m.session_id = o.id AND m.type = 'assistant' AND m.data LIKE $like ESCAPE '\\'
          AND json_extract(c.value, '$.type') = 'text'`;
      const found = 'instr(lower(text), lower($query)) > 0';
      // Newest sessions first, stopping at a full page: common words return at once, and a
      // rare one scans the history once rather than per session.
      rows.push(
        ...(database
          .prepare(
            `
        WITH ordered AS MATERIALIZED (
          SELECT s.id, s.time_created AS created FROM ${table} s
          WHERE ${root} AND instr(lower(coalesce(s.title, '')), lower($query)) = 0
            ${anchor?.rank === 1 ? after : ''}
          ORDER BY s.time_created DESC, s.id DESC
        ), hits AS (
          SELECT o.id, o.created FROM ordered o
          WHERE EXISTS (SELECT 1 FROM (${userText}) WHERE ${found})
            OR EXISTS (SELECT 1 FROM (${assistantText}) WHERE ${found})
          LIMIT $limit
        )
        SELECT o.id, o.created, 1 AS rank,
          (SELECT substr(text, max(1, instr(lower(text), lower($query)) - 60), 220)
           FROM (${userText} UNION ALL ${assistantText}) WHERE ${found} LIMIT 1) AS excerpt
        FROM hits o
        ORDER BY o.created DESC, o.id DESC
      `,
          )
          .all({
            query,
            like,
            limit: 51 - rows.length,
            ...(anchor?.rank === 1 ? { created: anchor.created, id: anchor.id } : {}),
          }) as Match[]),
      );
    }
    parentPort.postMessage(
      rows.map((row) => ({
        ...row,
        ...(row.excerpt ? { excerpt: row.excerpt.replace(/\s+/g, ' ').trim().slice(0, 220) } : {}),
      })),
    );
  } finally {
    database.close();
  }
}
