import { basename, dirname, isAbsolute, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Hono } from 'hono';
import { z } from 'zod';
import { OpenCodeBackend } from './opencode';
import { GatewayError } from './errors';
import { localFile } from './local-files';
import { sendFile } from './media';

const imageInput = z.object({
  path: z
    .string()
    .min(1)
    .max(4096)
    .refine((path) => !path.includes('\0')),
});

export function imageRoutes(backend: OpenCodeBackend, shutdown: AbortSignal) {
  const app = new Hono();
  app.get('/:id/image', async (c) => {
    const input = imageInput.safeParse(c.req.query());
    if (!input.success) return c.json({ message: 'Provide an image path.' }, 400);
    let path = input.data.path;
    if (/^file:/i.test(path)) {
      try {
        path = fileURLToPath(path);
      } catch {
        return c.json({ message: 'Invalid local image URL.' }, 400);
      }
    }
    if (path.includes('\0') || (!isAbsolute(path) && /^[a-z][a-z\d+.-]*:/i.test(path)))
      return c.json({ message: 'Provide a local image path.' }, 400);
    const absolute = await backend.request(c.req.raw.signal, async (client, options) =>
      resolve(
        (await client.session.get({ sessionID: c.req.param('id') }, options)).location.directory,
        path,
      ),
    );
    // Native reads are location-relative. Generated previews can live outside the
    // project (e.g. in a temporary directory), so scope the read to their parent.
    const location = { directory: dirname(absolute) };
    const name = basename(absolute);
    const bytes = await backend
      .request(c.req.raw.signal, (client, options) =>
        client.file.read({ location, path: name }, options),
      )
      .catch(async (error: unknown) => {
        // Over the native read's preview bound: stream it from disk when OpenCode is local.
        if (error instanceof GatewayError && error.status === 413 && (await backend.localService()))
          return undefined;
        throw error;
      });
    c.header('Cache-Control', 'private, max-age=60');
    c.header('Content-Security-Policy', "default-src 'none'; style-src 'unsafe-inline'; sandbox");
    if (!bytes) {
      const target = await localFile(location.directory, name);
      const head = new Uint8Array(4096);
      const { bytesRead } = await target.file.read(head, 0, head.length, 0);
      const mime = imageMime(head.subarray(0, bytesRead));
      if (!mime) {
        await target.file.close();
        return c.json({ message: 'This file is not a supported image.' }, 415);
      }
      return sendFile(c, target, mime, shutdown);
    }
    const mime = imageMime(bytes);
    if (!mime) return c.json({ message: 'This file is not a supported image.' }, 415);
    c.header('Content-Type', mime);
    return c.body(Buffer.from(bytes));
  });
  return app;
}

export function imageMime(bytes: Uint8Array) {
  if (bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47)
    return 'image/png';
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return 'image/jpeg';
  if (String.fromCharCode(...bytes.slice(0, 3)) === 'GIF') return 'image/gif';
  if (
    String.fromCharCode(...bytes.slice(0, 4)) === 'RIFF' &&
    String.fromCharCode(...bytes.slice(8, 12)) === 'WEBP'
  )
    return 'image/webp';
  if (isSvg(bytes)) return 'image/svg+xml';
}

function isSvg(bytes: Uint8Array) {
  const start = new TextDecoder().decode(bytes.slice(0, 4096));
  return /^\s*(?:<\?xml[^>]*\?>\s*)?(?:<!--[\s\S]*?-->\s*)*<svg(?:\s|>)/i.test(start);
}
