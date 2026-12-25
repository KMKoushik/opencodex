import { randomUUID } from 'node:crypto';
import type { MiddlewareHandler } from 'hono';
import { routePath } from 'hono/route';

/** Low-volume lifecycle events only. Never include credentials, URLs or request bodies. */
export type GatewayLog = (event: string, fields?: Record<string, unknown>) => void;

declare module 'hono' {
  interface ContextVariableMap {
    requestId?: string;
  }
}

export function traceRequests(log: GatewayLog): MiddlewareHandler {
  return async (c, next) => {
    const requestId = randomUUID();
    c.set('requestId', requestId);
    const method = c.req.method;
    const sessionId = /^\/api\/sessions\/(ses_[a-zA-Z0-9_-]{1,128})(?:\/|$)/.exec(c.req.path)?.[1];
    const started = performance.now();
    const fields = () => ({
      requestId,
      method,
      sessionId,
      route: routePath(c),
      durationMs: Math.round(performance.now() - started),
    });
    // Also leave a breadcrumb for requests that never return.
    const slow = setTimeout(() => log('http.slow', fields()), 2_000);
    try {
      await next();
    } finally {
      clearTimeout(slow);
      log('http.request', { ...fields(), status: c.res.status });
    }
  };
}
