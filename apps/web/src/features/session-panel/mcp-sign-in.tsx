import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useState, type FormEvent } from 'react';
import type { McpSignIn as Attempt } from '@opencodex/contracts';
import { Button } from '../../components/ui/button';
import { api } from '../../lib/api';
import { remoteClient } from '../../lib/remote';

/**
 * Signs in to an MCP server through OpenCode's native OAuth. The browser redirects to a
 * callback on the computer running OpenCode, so a browser elsewhere (remote access, or an
 * external service) finishes by pasting the address it ends on.
 */
export function McpSignIn({ directory, server }: { directory: string; server: string }) {
  const client = useQueryClient();
  const [attempt, setAttempt] = useState<Attempt>();
  const [pasting, setPasting] = useState(remoteClient);
  const [code, setCode] = useState('');
  const start = useMutation({
    mutationFn: async () => {
      const started = await api.mcpSignIn(directory, server);
      // Without paste support only a browser on OpenCode's computer reaches its callback.
      if (remoteClient && started.mode === 'auto' && !started.paste) {
        await api.mcpSignInCancel(directory, started).catch(() => undefined);
        throw new Error(
          'This OpenCode can only finish sign-in on its own computer. Sign in from OpenCodex there.',
        );
      }
      return started;
    },
    onSuccess: (started) => {
      setAttempt(started);
      setCode('');
      // Electron hands this to the system browser; a blocked popup still has the link below.
      window.open(started.url, '_blank', 'noopener,noreferrer');
    },
  });
  const status = useQuery({
    queryKey: ['mcp-sign-in', directory, attempt?.attemptID],
    queryFn: ({ signal }) => api.mcpSignInStatus(directory, attempt!, signal),
    enabled: Boolean(attempt),
    gcTime: 0,
    retry: 2,
    refetchInterval: (query) =>
      query.state.status !== 'error' && (query.state.data?.status ?? 'pending') === 'pending'
        ? 1_000
        : false,
  });
  const complete = useMutation({
    mutationFn: () => api.mcpSignInComplete(directory, attempt!, code.trim()),
    onSuccess: () => void status.refetch(),
  });
  const cancel = useMutation({
    mutationFn: () => api.mcpSignInCancel(directory, attempt!),
    onSuccess: () => reset(),
  });
  const result = status.data?.status;
  useEffect(() => {
    if (result !== 'complete') return;
    // OpenCode reconnects the server itself; show its new status before dropping this state.
    void client
      .invalidateQueries({ queryKey: ['workspace', 'mcp', directory] })
      .finally(() => setAttempt(undefined));
  }, [client, directory, result]);

  function reset() {
    setAttempt(undefined);
    start.reset();
    complete.reset();
    cancel.reset();
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    if (code.trim() && !complete.isPending) complete.mutate();
  }

  const failure =
    status.data?.status === 'failed'
      ? `Sign-in failed: ${status.data.message}`
      : result === 'expired'
        ? 'The sign-in timed out. Try again.'
        : (status.error?.message ?? start.error?.message);

  if (!attempt || failure)
    return (
      <div className="mcp-sign-in">
        {failure && (
          <p className="session-panel-note text-error" role="alert">
            {failure}
          </p>
        )}
        <Button
          variant="secondary"
          size="sm"
          disabled={start.isPending}
          onClick={() => {
            reset();
            start.mutate();
          }}
        >
          {start.isPending ? 'Starting…' : failure ? 'Try again' : 'Sign in'}
        </Button>
      </div>
    );

  const codeMode = attempt.mode === 'code';
  return (
    <div className="mcp-sign-in" aria-live="polite">
      <p className="session-panel-note" role="status">
        {result === 'complete'
          ? 'Signed in. Connecting…'
          : codeMode
            ? 'Sign in in your browser, then paste the code it shows.'
            : remoteClient
              ? 'Sign in on this device, then paste the address your browser ends on.'
              : 'Waiting for sign-in in your browser…'}
      </p>
      <div className="mcp-sign-in-actions">
        <a className="mcp-sign-in-link" href={attempt.url} target="_blank" rel="noreferrer">
          Open sign-in page
        </a>
        <Button
          variant="ghost"
          size="sm"
          disabled={cancel.isPending || result === 'complete'}
          onClick={() => cancel.mutate()}
        >
          Cancel
        </Button>
      </div>
      {(codeMode || attempt.paste) &&
        result !== 'complete' &&
        (pasting || codeMode ? (
          <form className="mcp-sign-in-paste" onSubmit={submit}>
            {!codeMode && (
              <p className="session-panel-note">
                If the browser shows a page that can’t load, copy its address and paste it here.
              </p>
            )}
            <div className="mcp-sign-in-actions">
              <input
                className="mcp-sign-in-input"
                value={code}
                onChange={(event) => {
                  setCode(event.target.value);
                  complete.reset();
                }}
                placeholder={codeMode ? 'Code' : 'http://127.0.0.1:…/callback?code=…'}
                aria-label={codeMode ? 'Sign-in code' : 'Address from the browser'}
                autoComplete="off"
                spellCheck={false}
              />
              <Button
                type="submit"
                variant="secondary"
                size="sm"
                disabled={!code.trim() || complete.isPending}
              >
                {complete.isPending ? 'Finishing…' : 'Finish'}
              </Button>
            </div>
            {complete.error && (
              <p className="session-panel-note text-error" role="alert">
                {complete.error.message}
              </p>
            )}
          </form>
        ) : (
          <button type="button" className="mcp-sign-in-link" onClick={() => setPasting(true)}>
            Browser can’t reach this computer?
          </button>
        ))}
      {cancel.error && (
        <p className="session-panel-note text-error" role="alert">
          {cancel.error.message}
        </p>
      )}
    </div>
  );
}
