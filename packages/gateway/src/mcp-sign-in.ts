import { Hono } from 'hono';
import type { OpenCodeClient } from '@opencode/client';
import {
  mcpSignInCompleteSchema,
  mcpSignInSchema,
  projectInputSchema,
  type McpSignIn,
  type McpSignInStatus,
} from '@opencodex/contracts';
import { GatewayError } from './errors';
import type { OpenCodeBackend } from './opencode';

const tagOf = (error: unknown) =>
  error instanceof Error ? (error as { _tag?: string })._tag : undefined;

/**
 * MCP sign-in through OpenCode's native integration OAuth, as OpenCode's app and
 * `opencode mcp auth` do it. OpenCode keeps the credential and reconnects the server.
 */
export function mcpSignInRoutes(backend: OpenCodeBackend) {
  const app = new Hono();

  // OpenCode explains rejected pastes ("Paste the full URL…") and ended attempts in plain words.
  const run = <T>(
    signal: AbortSignal,
    operation: (client: OpenCodeClient, options: { signal: AbortSignal }) => Promise<T>,
  ) =>
    backend.request(signal, async (client, options) => {
      try {
        return await operation(client, options);
      } catch (error) {
        const tag = tagOf(error);
        if (tag === 'InvalidRequestError') throw new GatewayError((error as Error).message, 400);
        if (tag === 'IntegrationAttemptNotFoundError')
          throw new GatewayError('This sign-in has ended. Start it again.', 404);
        throw error;
      }
    });

  app.post('/', async (c) => {
    const input = mcpSignInSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success) return c.json({ message: 'Choose an MCP server to sign in to.' }, 400);
    const { directory, server: name } = input.data;
    const location = { directory };
    return c.json(
      await run<McpSignIn>(c.req.raw.signal, async (client, options) => {
        const server = (await client.mcp.list({ location }, options)).data.find(
          (item) => item.name === name,
        );
        if (!server) throw new GatewayError(`The MCP server “${name}” was not found.`, 404);
        if (server.status.status === 'connected')
          throw new GatewayError(`${name} is already connected.`, 409);
        const integrationID = server.integrationID;
        const integration = integrationID
          ? (await client.integration.get({ integrationID, location }, options)).data
          : undefined;
        // Like OpenCode's app, only sign-ins that need no extra answers start from a button.
        const method = integration?.methods.find(
          (item) => item.type === 'oauth' && !item.form?.length,
        );
        if (!integrationID || !method || method.type !== 'oauth')
          throw new GatewayError(
            `${name} doesn’t offer a browser sign-in. Run \`opencode mcp auth ${name}\` on the computer running OpenCode.`,
            422,
          );
        const attempt = (
          await client.integration.oauth.connect(
            { integrationID, methodID: method.id, location },
            options,
          )
        ).data;
        return {
          integrationID,
          attemptID: attempt.attemptID,
          url: attempt.url,
          mode: attempt.mode,
          // Not in the pinned client's types yet; OpenCode 2.4 sends it.
          paste: (attempt as { paste?: boolean }).paste === true,
        };
      }),
    );
  });

  const attemptOf = (c: { req: { param: (key: string) => string } }) => {
    const integrationID = c.req.param('integrationID');
    const attemptID = c.req.param('attemptID');
    if (integrationID.length > 512 || attemptID.length > 512)
      throw new GatewayError('This sign-in was not found.', 404);
    return { integrationID, attemptID };
  };

  app.get('/:integrationID/:attemptID', async (c) => {
    const input = projectInputSchema.safeParse({ directory: c.req.query('directory') });
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    const attempt = { ...attemptOf(c), location: input.data };
    const status = await run(c.req.raw.signal, async (client, options) => {
      return (await client.integration.oauth.status(attempt, options)).data;
    });
    return c.json<McpSignInStatus>(
      status.status === 'failed'
        ? { status: 'failed', message: status.message }
        : { status: status.status },
    );
  });

  app.post('/:integrationID/:attemptID/complete', async (c) => {
    const input = mcpSignInCompleteSchema.safeParse(await c.req.json().catch(() => null));
    if (!input.success)
      return c.json({ message: 'Paste the full address from your browser’s address bar.' }, 400);
    const { directory, code } = input.data;
    await run(c.req.raw.signal, (client, options) =>
      client.integration.oauth.complete(
        { ...attemptOf(c), location: { directory }, code },
        options,
      ),
    );
    return c.json({ ok: true });
  });

  app.delete('/:integrationID/:attemptID', async (c) => {
    const input = projectInputSchema.safeParse({ directory: c.req.query('directory') });
    if (!input.success) return c.json({ message: 'Choose a project first.' }, 400);
    await run(c.req.raw.signal, (client, options) =>
      client.integration.oauth.cancel({ ...attemptOf(c), location: input.data }, options),
    ).catch((error) => {
      // An attempt that already ended needs no cancelling.
      if (!(error instanceof GatewayError && error.status === 404)) throw error;
    });
    return c.json({ ok: true });
  });

  return app;
}
