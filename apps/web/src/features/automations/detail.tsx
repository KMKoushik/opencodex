import {
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  ArrowDown01Icon,
  ArrowUp01Icon,
  CommandLineIcon,
  Copy01Icon,
  Message01Icon,
  SourceCodeIcon,
  Tick02Icon,
} from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import type { Automation } from '@opencodex/contracts';
import { Button } from '../../components/ui/button';
import { api } from '../../lib/api';
import { actionBody, localDate, relativeTime, triggerLabel } from './navigation';

const Script = lazy(() => import('./script'));

function Copy({ text, label }: { text: string; label: string }) {
  const [status, setStatus] = useState('');
  useEffect(() => {
    if (!status) return;
    const timer = setTimeout(() => setStatus(''), 2000);
    return () => clearTimeout(timer);
  }, [status]);
  return (
    <Button
      size="icon"
      variant="ghost"
      title={status || `Copy ${label}`}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setStatus('Copied');
        } catch {
          setStatus('Copy failed');
        }
      }}
    >
      <HugeiconsIcon icon={status === 'Copied' ? Tick02Icon : Copy01Icon} size={15} />
      {status === 'Copy failed' && <span role="alert">{status}</span>}
    </Button>
  );
}

/** Measure wrapped lines without replacing the text (copy always includes the whole body). */
function Section({
  title,
  description,
  text,
  kind,
}: {
  title: string;
  description?: ReactNode;
  text: string;
  kind: 'prompt' | 'code' | 'shell' | 'args' | 'output';
}) {
  const ref = useRef<HTMLPreElement>(null);
  const [long, setLong] = useState(false);
  const [open, setOpen] = useState(false);
  useLayoutEffect(() => {
    const node = ref.current!;
    const observer = new ResizeObserver(() => setLong(node.offsetHeight > 12 * 20));
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const icon =
    kind === 'prompt'
      ? Message01Icon
      : kind === 'args' || kind === 'code'
        ? SourceCodeIcon
        : CommandLineIcon;
  return (
    <section>
      <h3>
        <HugeiconsIcon icon={icon} size={16} />
        {title}
        <Copy text={text} label={title.toLowerCase()} />
      </h3>
      {description && <p className="auto-description">{description}</p>}
      <div className="auto-body" data-folded={long && !open}>
        <pre ref={ref} data-kind={kind}>
          {kind === 'code' || kind === 'args' ? (
            <Suspense fallback={text}>
              <Script text={text} json={kind === 'args'} />
            </Suspense>
          ) : (
            text
          )}
        </pre>
      </div>
      {long && (
        <button className="auto-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? 'Show less' : 'Read more'}
          <HugeiconsIcon icon={open ? ArrowUp01Icon : ArrowDown01Icon} size={13} />
        </button>
      )}
    </section>
  );
}

function SessionLink({ id, open }: { id: string; open: (id: string) => Promise<void> }) {
  const [error, setError] = useState(false);
  const info = useQuery({
    queryKey: ['chat', id, 'info'],
    queryFn: ({ signal }) => api.session(id, signal),
    staleTime: 30_000,
    retry: false,
  });
  return (
    <>
      <button
        className="auto-link"
        title={id}
        onClick={() => void open(id).catch(() => setError(true))}
      >
        {info.data?.title || 'another session'} <span aria-hidden="true">↗</span>
      </button>
      {error && (
        <span role="alert" className="text-error">
          {' '}
          Couldn’t open this session.
        </span>
      )}
    </>
  );
}

function instant(time: number, tz: string) {
  const date = new Date(time);
  try {
    return date.toLocaleString(undefined, {
      dateStyle: 'medium',
      timeStyle: 'short',
      timeZone: tz,
    });
  } catch {
    return date.toISOString();
  }
}

export function AutomationDetail({
  job,
  project,
  openSession,
  draft,
  mutate,
  busy,
  running,
  error,
  edit,
  remove,
}: {
  job: Automation;
  project?: string;
  openSession: (id: string) => Promise<void>;
  draft: (directory: string, text: string) => void;
  mutate: (op: 'pause' | 'resume' | 'run') => void;
  busy: boolean;
  running: boolean;
  error: ReactNode;
  edit?: () => void;
  remove: () => void;
}) {
  const { action, trigger, status, tz, lastOutput, expires, lastRunAt, nextDueAt } = job;
  const failed = job.lastOutcome === 'failed' && status !== 'done';
  const paused = status === 'paused';
  const active = status === 'active';
  const live = active && trigger.type === 'event';
  const working = running || job.running;
  const state = working
    ? 'Running'
    : failed
      ? 'Failed'
      : live
        ? 'Live'
        : paused
          ? 'Paused'
          : active
            ? 'Active'
            : job.lastOutcome === 'expired'
              ? expires
                ? `Ended ${localDate(expires)}`
                : 'Expired'
              : 'Completed';
  const when = (at: number) => (
    <time dateTime={new Date(at).toISOString()} title={`${instant(at, tz)} ${tz}`}>
      {relativeTime(at)} · {localDate(at)}
    </time>
  );
  const resume = (
    <Button variant="secondary" size="sm" disabled={busy} onClick={() => mutate('resume')}>
      Resume
    </Button>
  );
  const session = (id: string) => <SessionLink key={id} id={id} open={openSession} />;
  const description =
    action.type === 'shell' ? (
      'Runs a shell command'
    ) : action.type === 'code' ? (
      <>
        Runs a script and messages the session if it returns <code>send</code>
      </>
    ) : action.to?.subagent ? (
      `Sends a prompt to a new ${action.to.subagent} subagent`
    ) : (
      <>
        Sends a prompt to {action.to?.session ? session(action.to.session) : 'the creating session'}
      </>
    );
  function fix() {
    const output = Array.from(lastOutput?.trim().slice(-4000) ?? '')
      .slice(-2000)
      .join('');
    draft(
      job.directory,
      `Fix the failing automation “${job.name}” (${job.id}).${output ? `\n\nError:\n${output}` : ''}`,
    );
  }
  return (
    <article className="auto-detail" aria-label={job.name}>
      <header>
        <div className="auto-heading">
          <h2 title={job.name}>{job.name}</h2>
          <p>
            <span data-state={failed ? 'failed' : live ? 'live' : undefined}>{state}</span> ·{' '}
            <span
              title={
                trigger.type === 'cron'
                  ? trigger.cron
                  : trigger.type === 'event'
                    ? JSON.stringify(trigger.args)
                    : tz
              }
            >
              {triggerLabel(job)}
            </span>
            {project && ` · ${project}`}
          </p>
        </div>
        <div className="auto-controls">
          {active && !live && (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy || working}
              onClick={() => mutate('run')}
            >
              {working ? 'Running…' : 'Run now'}
            </Button>
          )}
          {active ? (
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => mutate('pause')}>
              Pause
            </Button>
          ) : (
            paused && resume
          )}
          {edit && (
            <Button size="sm" variant="secondary" disabled={busy} onClick={edit}>
              Edit
            </Button>
          )}
          <Button
            size="sm"
            variant="secondary"
            className="auto-danger"
            disabled={busy}
            onClick={remove}
          >
            Delete
          </Button>
        </div>
        {error}
      </header>
      <div className="auto-columns">
        <div className="auto-scroll scrollbar-on-hover">
          <Section
            title="Action"
            kind={action.type}
            description={description}
            text={actionBody(action)}
          />
          {action.type === 'code' && action.args != null && (
            <Section
              title="Arguments"
              kind="args"
              description="Passed to the script as input.args"
              text={JSON.stringify(action.args, null, 2)}
            />
          )}
        </div>
        <div className="auto-scroll scrollbar-on-hover">
          {failed ? (
            <section role="alert" className="auto-failure">
              <h3>
                {paused ? 'Paused after a failure' : 'Last run failed'}
                {lastOutput && <Copy text={lastOutput} label="last output" />}
              </h3>
              {lastRunAt && <p className="auto-description">{when(lastRunAt)}</p>}
              {lastOutput && <pre>{lastOutput}</pre>}
              <div className="auto-controls">
                <Button size="sm" variant="secondary" onClick={fix}>
                  Fix in session
                </Button>
                {paused && resume}
              </div>
            </section>
          ) : (
            lastOutput && (
              <Section
                title="Last output"
                kind="output"
                text={lastOutput}
                description={lastRunAt && when(lastRunAt)}
              />
            )
          )}
          <section>
            <h3>Details</h3>
            <dl>
              {active && nextDueAt && (
                <>
                  <dt>Next run</dt>
                  <dd>{when(nextDueAt)}</dd>
                </>
              )}
              <dt>Runs in</dt>
              <dd>
                <code>{job.directory}</code>
                <Copy text={job.directory} label="directory" />
              </dd>
              {job.sessionID && (
                <>
                  <dt>Created by</dt>
                  <dd>{session(job.sessionID)}</dd>
                </>
              )}
              {expires && status !== 'done' && (
                <>
                  <dt>Expires</dt>
                  <dd title={`${instant(expires, tz)} ${tz}`}>{localDate(expires)}</dd>
                </>
              )}
            </dl>
          </section>
        </div>
      </div>
    </article>
  );
}
