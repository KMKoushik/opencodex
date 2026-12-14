import { createHash } from 'node:crypto';
import { Hono } from 'hono';
import { bodyLimit } from 'hono/body-limit';
import { z } from 'zod';
import {
  MAX_PREVIEW_BYTES,
  workspaceFileInputSchema,
  workspaceWriteSchema,
  projectInputSchema,
  type FileDiffInfo,
  type WorkspaceFile,
} from '@opencodex/contracts';
import { OpenCodeBackend } from './opencode';
import { GatewayError } from './errors';
import { imageMime } from './images';
import { imageFileMime, mediaMime } from './media';
import { localFile } from './local-files';

/** A folder opened from a link lists at most this many entries. */
const MAX_FOLDER_ENTRIES = 1000;
const version = (bytes: Uint8Array) => createHash('sha256').update(bytes).digest('hex');
const browseInput = projectInputSchema.extend({
  path: workspaceFileInputSchema.shape.path.optional(),
  query: z.string().max(256).optional(),
});
const diffInput = projectInputSchema.extend({
  path: workspaceFileInputSchema.shape.path.optional(),
  mode: z.enum(['working', 'branch']).default('working'),
  // Whole-file context, fetched only when a reader expands collapsed lines.
  full: z.literal('1').optional(),
});

export function workspaceRoutes(backend: OpenCodeBackend) {
  const app = new Hono();
  // The pinned V2 API has no per-file diff operation. Share one short-lived,
  // bounded snapshot across file selections instead of fetching every patch again.
  const snapshots = new Map<
    string,
    { expires: number; data: Promise<Map<string, FileDiffInfo>> }
  >();
  const writes = new Map<string, Promise<unknown>>();
  app.get('/files', async (c) => {
    const input = browseInput.safeParse(c.req.query());
    if (!input.success)
      return c.json({ message: 'Choose a project-relative folder or search.' }, 400);
    const { directory, path, query } = input.data;
    return c.json(
      await backend.request(
        c.req.raw.signal,
        async (client, options) =>
          (query
            ? await client.file.find(
                { location: { directory }, query, type: 'file', limit: 200 },
                options,
              )
            : await client.file.list({ location: { directory }, path }, options)
          ).data,
      ),
    );
  });
  app.get('/file', async (c) => {
    const input = workspaceFileInputSchema.safeParse(c.req.query());
    if (!input.success) return c.json({ message: 'Choose a file within the project.' }, 400);
    const { directory, path } = input.data;
    const media = mediaMime(path);
    if (media) {
      await backend.requireLocalFiles();
      const { file, info } = await localFile(directory, path);
      await file.close();
      return c.json(
        (media === 'application/pdf'
          ? { kind: 'pdf', bytes: info.size }
          : { kind: 'video', mime: media, bytes: info.size }) satisfies WorkspaceFile,
      );
    }
    // Large images stream from `/media`: OpenCode's native read is bounded for previews.
    if (imageFileMime(path) && (await backend.localService())) {
      // Anything odd (missing, a folder) falls through to the native read and its answer.
      const target = await localFile(directory, path).catch(() => undefined);
      await target?.file.close();
      if (target && target.info.size > MAX_PREVIEW_BYTES)
        return c.json({
          kind: 'image',
          bytes: target.info.size,
          uri: `/api/workspace/media?${new URLSearchParams({ directory, path })}`,
        } satisfies WorkspaceFile);
    }
    let bytes: Uint8Array;
    try {
      bytes = await backend.request(c.req.raw.signal, (client, options) =>
        client.file.read({ location: { directory }, path }, options),
      );
    } catch (error) {
      // Only after a failed read, so files cost no extra request: a folder lists instead.
      const entries = await backend
        .request(c.req.raw.signal, (client, options) =>
          client.file.list({ location: { directory }, path }, options),
        )
        .then((result) => result.data)
        .catch(() => undefined);
      if (entries)
        return c.json({
          kind: 'directory',
          entries: entries
            .slice(0, MAX_FOLDER_ENTRIES)
            .map((entry) => ({ path: entry.path, type: entry.type })),
          truncated: entries.length > MAX_FOLDER_ENTRIES,
        } satisfies WorkspaceFile);
      // macOS keeps a background OpenCode service out of Downloads, Desktop and Documents
      // until it's granted access; the app serving this may have it. Local services only.
      const target = (await backend.localService())
        ? await localFile(directory, path).catch(() => undefined)
        : undefined;
      if (!target) throw error;
      try {
        if (target.info.size > MAX_PREVIEW_BYTES) {
          if (!imageFileMime(path))
            throw new GatewayError('File exceeds the 2 MiB preview and editing limit.', 413);
          return c.json({
            kind: 'image',
            bytes: target.info.size,
            uri: `/api/workspace/media?${new URLSearchParams({ directory, path })}`,
          } satisfies WorkspaceFile);
        }
        bytes = await target.file.readFile();
      } finally {
        await target.file.close();
      }
    }
    const mime = imageMime(bytes);
    if (mime)
      return c.json({
        kind: 'image',
        bytes: bytes.length,
        uri: `data:${mime};base64,${Buffer.from(bytes).toString('base64')}`,
      } satisfies WorkspaceFile);
    if (/\.docx$/i.test(path))
      return c.json({
        kind: 'docx',
        data: Buffer.from(bytes).toString('base64'),
        version: version(bytes),
        bytes: bytes.length,
      } satisfies WorkspaceFile);
    const text = decodeText(bytes);
    return c.json(
      text === undefined
        ? ({ kind: 'binary', bytes: bytes.length } satisfies WorkspaceFile)
        : ({
            kind: 'text',
            text,
            bytes: bytes.length,
            version: version(bytes),
          } satisfies WorkspaceFile),
    );
  });
  app.put(
    '/file',
    bodyLimit({
      maxSize: MAX_PREVIEW_BYTES * 6 + 16384,
      onError: (c) => c.json({ message: 'File exceeds the editing limit.' }, 413),
    }),
    async (c) => {
      const input = workspaceWriteSchema.safeParse(await c.req.json().catch(() => null));
      if (!input.success)
        return c.json(
          { message: 'Provide a project-relative file, content, and its original version.' },
          400,
        );
      const { directory, path, text } = input.data;
      const payload = new TextEncoder().encode(text);
      if (payload.length > MAX_PREVIEW_BYTES)
        return c.json({ message: 'File exceeds the 2 MiB editing limit.' }, 413);
      const key = JSON.stringify([directory, path]);
      const previous = writes.get(key);
      const operation = (async () => {
        await previous?.catch(() => undefined);
        return backend.request(c.req.raw.signal, async (client, options) => {
          const current = await client.file.read({ location: { directory }, path }, options);
          if (version(current) !== input.data.version)
            throw new GatewayError(
              'This file changed on disk. Your edits are preserved. Review the disk version before saving.',
              409,
            );
          await client.file.write({ location: { directory }, path, payload }, options);
          snapshots.clear();
          return {
            kind: 'text',
            text,
            bytes: payload.length,
            version: version(payload),
          } satisfies WorkspaceFile;
        });
      })();
      writes.set(key, operation);
      try {
        return c.json(await operation);
      } finally {
        if (writes.get(key) === operation) writes.delete(key);
      }
    },
  );
  app.get('/diff', async (c) => {
    const input = diffInput.safeParse(c.req.query());
    if (!input.success)
      return c.json({ message: 'Choose a changed file and a valid comparison.' }, 400);
    const { directory, path, mode, full } = input.data;
    const key = JSON.stringify([directory, mode, full]);
    let snapshot = snapshots.get(key);
    if (!snapshot || snapshot.expires < Date.now()) {
      // At most two repository snapshots; upstream response bytes are bounded too.
      if (snapshots.size >= 2) snapshots.delete(snapshots.keys().next().value!);
      const data = backend.request(AbortSignal.timeout(30_000), async (client, options) => {
        const result = await client.vcs.diff(
          { location: { directory }, mode, context: full ? 2_147_483_647 : 3 },
          options,
        );
        return new Map(result.data.map((file) => [file.file, file]));
      });
      snapshot = { expires: Date.now() + 2000, data };
      snapshots.set(key, snapshot);
      const current = snapshot;
      void data.catch(() => {
        if (snapshots.get(key) === current) snapshots.delete(key);
      });
    }
    const files = await snapshot.data;
    if (!path)
      return c.json(
        [...files.values()].map(({ file, additions, deletions, status }) => ({
          file,
          additions,
          deletions,
          status,
        })),
      );
    const file = files.get(path);
    return c.json(file ?? null);
  });
  return { app, invalidate: () => snapshots.clear() };
}

function decodeText(bytes: Uint8Array) {
  if (bytes.includes(0)) return;
  try {
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return undefined;
  }
}
