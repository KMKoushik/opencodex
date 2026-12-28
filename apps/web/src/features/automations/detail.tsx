import { lazy, Suspense, useEffect, useState, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  ArrowRight01Icon,
  ArrowUpRight01Icon,
  AlertCircleIcon,
  CheckmarkCircle02Icon,
  Clock01Icon,
  Copy01Icon,
  Delete02Icon,
  Folder01Icon,
  Message01Icon,
  PauseIcon,
  PencilEdit02Icon,
  PlayIcon,
  Tick02Icon,
} from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import type { Automation } from '@opencodex/contracts';
import Markdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { Button } from '../../components/ui/button';
import { api } from '../../lib/api';
import { MarkdownLink } from '../chat/markdown-link';
import { MarkdownTable } from '../chat/markdown-table';
import { ProjectActions } from '../projects/project-actions';
import {
  actionBody,
  localDate,
  outcomeLabel,
  projectName,
  sessionQuery,
  triggerLabel,
} from './navigation';
import { NextRun, Stamp } from './timing';

const Script = lazy(() => import('./script'));
type OpenSession = (id: string, messageID?: string) => Promise<void>;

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

function Source({
  title,
  text,
  kind,
}: {
  title: string;
  text: string;
  kind: 'prompt' | 'code' | 'shell' | 'args' | 'output';
}) {
  const [open, setOpen] = useState(() => text.length <= 450 && text.split('\n', 10).length < 10);
  return (
    <section className="auto-source">
      <div className="auto-line">
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
          <HugeiconsIcon icon={ArrowRight01Icon} size={16} />
          {title}
        </button>
        <Copy text={text} label={title.toLowerCase()} />
      </div>
      {open &&
        (kind === 'prompt' && text.length <= 50_000 ? (
          <div className="auto-prompt markdown">
            <Markdown
              remarkPlugins={[remarkGfm]}
              components={{ a: MarkdownLink, table: MarkdownTable, img: ({ alt }) => <>{alt}</> }}
            >
              {text}
            </Markdown>
          </div>
        ) : (
          <pre>
            {kind === 'code' || kind === 'args' ? (
              <Suspense fallback={text}>
                <Script text={text} json={kind === 'args'} />
              </Suspense>
            ) : (
              text
            )}
          </pre>
        ))}
    </section>
  );
}

function ChatLink({ id, open }: { id: string; open: OpenSession }) {
  const info = useQuery(sessionQuery(id));
  return (
    <button type="button" className="auto-link" onClick={() => void open(id)}>
      {info.data ?? (info.isError ? 'Chat unavailable' : 'Open chat')}{' '}
      <HugeiconsIcon icon={ArrowUpRight01Icon} size={14} />
    </button>
  );
}

function duration(ms: number) {
  const seconds = Math.round(ms / 1000);
  if (seconds < 1) return '<1s';
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

function Runs({ job, id, open }: { job: Automation; id: string; open: OpenSession }) {
  // The shared active snapshot changes at the end of the chat turn, after the
  // scheduler has already recorded delivery. No polling or transcript subscription.
  const active = useQuery({
    queryKey: ['active'],
    queryFn: ({ signal }) => api.active(signal),
    select: (data) => !!data[id],
    refetchOnMount: false,
  });
  const history = useQuery({
    queryKey: ['automations', 'runs', job.id, id, job.runCount, !!active.data],
    queryFn: ({ signal }) => api.automationRuns(job.id, id, signal),
    retry: false,
    staleTime: 0,
    gcTime: 30_000,
  });
  if (history.error)
    return (
      <p role="alert">
        Couldn’t load recent chat runs.{' '}
        <Button size="sm" variant="secondary" onClick={() => void history.refetch()}>
          Retry
        </Button>
      </p>
    );
  if (!history.data?.length) return history.isPending ? <p>Loading recent runs…</p> : null;
  return (
    <section className="auto-history">
      <h2>Recent chat runs</h2>
      {history.data.map((run) => {
        const outcome = run.outcome;
        const label =
          outcome === 'succeeded'
            ? 'Succeeded'
            : outcome === 'failed'
              ? 'Failed'
              : outcome === 'interrupted'
                ? 'Interrupted'
                : 'Sent';
        return (
          <button
            className="auto-run"
            type="button"
            key={run.messageID}
            title={`Open run ${run.run} in chat`}
            onClick={() => void open(id, run.messageID)}
          >
            <span className="auto-run-label">
              <HugeiconsIcon
                size={16}
                icon={
                  outcome === 'succeeded'
                    ? CheckmarkCircle02Icon
                    : outcome
                      ? AlertCircleIcon
                      : Message01Icon
                }
                className={
                  outcome === 'succeeded' ? 'auto-good' : outcome === 'failed' ? 'text-error' : ''
                }
              />
              Run {run.run}
            </span>
            <span>{label}</span>
            <span className="auto-muted">
              {run.manual
                ? 'Manual'
                : run.late
                  ? `${run.dueAt ? `${duration(run.started - run.dueAt)} ` : ''}late`
                  : 'Scheduled'}
            </span>
            <span className="auto-muted">
              {run.duration !== undefined && duration(run.duration)}
            </span>
            <Stamp at={run.started} />
            <HugeiconsIcon icon={ArrowUpRight01Icon} size={15} />
          </button>
        );
      })}
    </section>
  );
}

export function AutomationDetail({
  job,
  back,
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
  back: ReactNode;
  openSession: OpenSession;
  draft: (directory: string, text: string) => void;
  mutate: (op: 'pause' | 'resume' | 'run') => void;
  busy: boolean;
  running: boolean;
  error: ReactNode;
  edit?: () => void;
  remove: () => void;
}) {
  const { action, trigger, status, lastOutput, expires, lastRunAt } = job;
  const [linkError, setLinkError] = useState(false);
  const open: OpenSession = async (id, messageID) => {
    try {
      await openSession(id, messageID);
    } catch {
      setLinkError(true);
    }
  };
  const failed = job.lastOutcome === 'failed';
  const paused = status === 'paused';
  const active = status === 'active';
  const working = running || job.running;
  const to = action.type === 'prompt' ? action.to : undefined;
  const prompted = lastOutput?.trim().match(/^Prompted (ses_[\w-]+)$/)?.[1];
  const destination = to?.session ?? (!to?.subagent ? job.sessionID : undefined);
  const historyID = prompted ?? destination;
  const session = (id: string) => <ChatLink id={id} open={open} />;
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
    <article className="auto-panel auto-detail" aria-label={job.name}>
      <header className="auto-title">
        {back}
        <div className="auto-controls">
          {active && trigger.type !== 'event' && (
            <Button disabled={busy || working} onClick={() => mutate('run')}>
              <HugeiconsIcon icon={PlayIcon} size={15} />
              {working ? 'Running…' : 'Run now'}
            </Button>
          )}
          {(active || paused) && (
            <Button
              variant={paused ? 'primary' : 'secondary'}
              disabled={busy}
              onClick={() => mutate(paused ? 'resume' : 'pause')}
            >
              <HugeiconsIcon icon={paused ? PlayIcon : PauseIcon} size={15} />
              {paused ? 'Resume' : 'Pause'}
            </Button>
          )}
          <ProjectActions
            name={job.name}
            actions={[
              ...(edit
                ? [{ label: 'Edit', icon: PencilEdit02Icon, onSelect: edit, disabled: busy }]
                : []),
              {
                label: 'Delete…',
                icon: Delete02Icon,
                danger: true,
                onSelect: remove,
                disabled: busy,
              },
            ]}
          />
        </div>
      </header>
      {error}
      {linkError && (
        <p role="alert" className="text-error">
          Couldn’t open this chat.
        </p>
      )}
      <div className="auto-intro">
        <h1>{job.name}</h1>
        <div className="auto-location">
          <span title={job.directory}>
            <HugeiconsIcon icon={Folder01Icon} size={16} />
            {projectName(job.directory)}
          </span>
          {to?.subagent ? (
            <span>New {to.subagent} subagent</span>
          ) : (
            destination && (
              <span>
                <HugeiconsIcon icon={Message01Icon} size={16} />
                {session(destination)}
              </span>
            )
          )}
        </div>
      </div>
      <dl className="auto-facts">
        <div>
          <dt>Schedule</dt>
          <dd title={trigger.type === 'cron' ? trigger.cron : job.tz}>{triggerLabel(job)}</dd>
        </div>
        {expires && (
          <div>
            <dt>{status === 'done' ? 'Expiry' : 'Ends'}</dt>
            <dd>
              <Stamp at={expires} />
            </dd>
          </div>
        )}
        <div>
          <dt>{active && !working && trigger.type !== 'event' ? 'Next run' : 'Status'}</dt>
          <dd>{running ? 'Running now' : <NextRun job={job} detail />}</dd>
        </div>
        <div>
          <dt>Last run</dt>
          <dd>
            <span data-outcome={job.lastOutcome}>
              {outcomeLabel(job, !!prompted || action.type === 'prompt')}
            </span>
            {lastRunAt && (
              <span className="auto-muted">
                {' '}
                · <Stamp at={lastRunAt} />
              </span>
            )}
            {job.runCount > 0 && (
              <span className="auto-muted">
                {' '}
                · {job.runCount} {job.runCount === 1 ? 'run' : 'runs'} total
              </span>
            )}
          </dd>
        </div>
      </dl>
      {failed ? (
        <section role="alert" className="auto-failure">
          <div className="auto-line">
            <h2>{paused ? 'Paused after a failure' : 'Last run failed'}</h2>
            {lastOutput && <Copy text={lastOutput} label="last output" />}
          </div>
          {lastOutput && <pre>{lastOutput}</pre>}
          <Button variant="secondary" onClick={fix}>
            Fix in chat
          </Button>
        </section>
      ) : prompted ? (
        prompted !== destination && <p>Prompt sent to {session(prompted)}</p>
      ) : (
        lastOutput && <Source title="Last output" kind="output" text={lastOutput} />
      )}
      {historyID && job.runCount > 0 && action.type !== 'shell' && (
        <Runs job={job} id={historyID} open={open} />
      )}
      <Source
        kind={action.type}
        title={{ prompt: 'Prompt', shell: 'Shell command', code: 'Script' }[action.type]}
        text={actionBody(action)}
      />
      {action.type === 'code' && action.args != null && (
        <Source title="Arguments" kind="args" text={JSON.stringify(action.args, null, 2)} />
      )}
      {trigger.type === 'event' && trigger.args && (
        <Source title="Event filters" kind="args" text={JSON.stringify(trigger.args, null, 2)} />
      )}
      <div className="auto-footer">
        <span>
          <HugeiconsIcon icon={Clock01Icon} size={15} />
          Created {localDate(job.time.created)}
          {job.sessionID && job.sessionID !== destination && <> in {session(job.sessionID)}</>}
        </span>
        <span>
          <code>{job.directory}</code>
          <Copy text={job.directory} label="directory" />
        </span>
      </div>
    </article>
  );
}
