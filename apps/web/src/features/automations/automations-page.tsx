import { memo, useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Add01Icon,
  ArrowDown01Icon,
  ArrowRight01Icon,
  Clock01Icon,
  CommandLineIcon,
  Message01Icon,
  Search01Icon,
  SourceCodeIcon,
} from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import type { Automation, AutomationChange, SessionInfo } from '@opencodex/contracts';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { api, GatewayRequestError } from '../../lib/api';
import { useDraftStore } from '../chat/draft-context';
import { NEW_CHAT_DRAFT } from '../chat/draft-store';
import { actionBody, automationExample, triggerLabel } from './navigation';
import { AutomationDetail } from './detail';
import { EditAutomation } from './edit';
import './automations.css';

const groups = ['active', 'paused', 'done'] as const;
const icons = { prompt: Message01Icon, code: SourceCodeIcon, shell: CommandLineIcon };
const labels = { active: 'Active', paused: 'Paused', done: 'Completed' };
const projectName = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
const order = (a: Automation, b: Automation) =>
  groups.indexOf(a.status) - groups.indexOf(b.status) ||
  (a.status === 'active' ? (a.nextDueAt ?? Infinity) - (b.nextDueAt ?? Infinity) : 0) ||
  b.time.updated - a.time.updated ||
  a.id.localeCompare(b.id);

type Props = {
  version?: string;
  selected: string;
  directory?: string;
  select: (id: string) => void;
  openSession: (id: string) => Promise<void>;
  draft: (directory: string, text: string) => void;
};

const AutomationRow = memo(function AutomationRow({
  job,
  current,
  select,
}: {
  job: Automation;
  current: boolean;
  select: Props['select'];
}) {
  const failed = job.lastOutcome === 'failed' && job.status !== 'done';
  const live = job.status === 'active' && job.trigger.type === 'event';
  const note = job.running ? 'Running' : failed ? 'Failed' : live ? 'Live' : undefined;
  return (
    <button
      className="auto-row"
      aria-current={current ? 'true' : undefined}
      aria-label={note ? `${job.name}, ${note}` : job.name}
      onClick={() => select(job.id)}
      title={job.name}
    >
      <span
        className="auto-icon"
        data-state={failed ? 'failed' : job.running || live ? 'live' : undefined}
      >
        <HugeiconsIcon icon={icons[job.action.type]} size={16} />
      </span>
      <span className="truncate">
        {job.name}
        <small className="truncate">{triggerLabel(job)}</small>
      </span>
    </button>
  );
});

export default function AutomationsPage({
  version,
  selected,
  select,
  directory,
  openSession,
  draft,
}: Props) {
  const client = useQueryClient();
  const drafts = useDraftStore();
  const [query, setQuery] = useState('');
  const [expanded, setExpanded] = useState(false);
  const [dialog, setDialog] = useState<{ kind: 'delete' | 'edit'; job: Automation }>();
  const [replacement, setReplacement] = useState<{ directory: string; text: string }>();
  const list = useQuery({
    queryKey: ['automations', 'list'],
    queryFn: ({ signal }) => api.automations(signal),
    enabled: !!version,
    retry: false,
    staleTime: 0,
    refetchInterval: ({ state }) =>
      state.error instanceof GatewayRequestError && state.error.status === 422
        ? false
        : state.data?.some((item) => item.running)
          ? 1000
          : 5000,
    refetchOnWindowFocus: true,
  });
  const jobs = useMemo(() => [...(list.data ?? [])].sort(order), [list.data]);
  const needle = query.trim().toLowerCase();
  const entries = useMemo(() => {
    if (!needle) return jobs;
    const title = (id?: string) =>
      id && client.getQueryData<SessionInfo>(['chat', id, 'info'])?.title;
    return jobs.filter((job) => {
      const target = job.action.type === 'prompt' ? job.action.to?.session : undefined;
      return [
        job.name,
        job.id,
        triggerLabel(job),
        job.directory,
        job.sessionID,
        title(job.sessionID),
        target,
        title(target),
        actionBody(job.action),
      ].some((part) => part?.toLowerCase().includes(needle));
    });
  }, [client, jobs, needle]);
  const current = entries.find((item) => item.id === selected) ?? entries[0];
  const folder = current?.directory ?? directory;
  const command = useQuery({
    queryKey: ['workspace', 'automation-command', folder],
    queryFn: ({ signal }) => api.automationDraft(folder, signal),
    enabled: !!version && list.isSuccess,
    retry: false,
    staleTime: 30_000,
  });
  function start(path: string, text: string) {
    const previous = drafts.getState().capture(NEW_CHAT_DRAFT);
    if (
      (previous.text && previous.text !== text) ||
      previous.attachments?.length ||
      previous.comments?.length
    )
      setReplacement({ directory: path, text });
    else draft(path, text);
  }
  const target = command.data?.directory;
  const change = useMutation({
    mutationFn: async ({ id, operation }: { id: string; operation: AutomationChange }) =>
      api.changeAutomation(id, operation),
    retry: false,
    onSuccess: (result, { id, operation }) => {
      setDialog(undefined);
      if ('id' in result) {
        client.setQueryData<Automation[]>(['automations', 'list'], (rows) =>
          rows?.map((row) => (row.id === id ? result : row)),
        );
      }
      if (operation === 'delete' && id === selected) select('');
    },
    onSettled: () => client.invalidateQueries({ queryKey: ['automations'] }),
  });
  const busy = change.isPending;
  const close = () => {
    setDialog(undefined);
    change.reset();
  };
  const failure = change.error && (
    <p className="text-error" role="alert">
      {change.error.message}
    </p>
  );
  const create = target && (() => start(target, automationExample));
  const showDone = expanded || !!needle;
  const multi = jobs.some((job) => projectName(job.directory) !== projectName(jobs[0]!.directory));
  const [major, minor] = (version ?? '').split('.').map(Number);
  const editable = Number(major) > 2 || (major === 2 && Number(minor) >= 6);

  return (
    <div className="automations">
      {!version || !jobs.length || list.isError ? (
        <>
          <h1 className="auto-title">Automations</h1>
          <div className="auto-empty" role={list.error ? 'alert' : 'status'}>
            <HugeiconsIcon icon={Clock01Icon} size={20} />
            <h2>
              {!version
                ? 'Connect to OpenCode to see automations.'
                : list.isError
                  ? 'Couldn’t load automations.'
                  : list.isPending
                    ? 'Loading automations…'
                    : 'No automations yet'}
            </h2>
            {version && list.error && (
              <>
                <p>{list.error.message}</p>
                <Button size="sm" variant="secondary" onClick={() => void list.refetch()}>
                  Retry
                </Button>
              </>
            )}
            {version && list.isSuccess && create && (
              <>
                <p>Describe a trigger and what should happen in a new session.</p>
                <Button size="sm" variant="secondary" onClick={create}>
                  <HugeiconsIcon icon={Add01Icon} size={14} />
                  Create an automation
                </Button>
              </>
            )}
          </div>
        </>
      ) : (
        <div className="auto-panel">
          <nav className="auto-index" aria-label="Automations">
            <div className="auto-title">
              <h1>Automations</h1>
              {create && (
                <Button size="icon" variant="ghost" title="New automation" onClick={create}>
                  <HugeiconsIcon icon={Add01Icon} size={18} />
                </Button>
              )}
            </div>
            <label className="auto-search">
              <HugeiconsIcon icon={Search01Icon} size={15} />
              <input
                type="search"
                aria-label="Search automations"
                placeholder="Search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
              />
            </label>
            <div className="auto-scroll scrollbar-on-hover">
              {!entries.length && <p className="sidebar-note">No automations match your search.</p>}
              {groups.map((status) => {
                const rows = entries.filter((item) => item.status === status);
                if (!rows.length) return null;
                return (
                  <section key={status} aria-label={labels[status]}>
                    {status === 'paused' && (
                      <h2 className="auto-group">
                        Paused <span>{rows.length}</span>
                      </h2>
                    )}
                    {status === 'done' && (
                      <button
                        className="auto-group"
                        aria-expanded={showDone}
                        onClick={() => setExpanded(!expanded)}
                      >
                        Completed <span>{rows.length}</span>
                        <HugeiconsIcon
                          icon={showDone ? ArrowDown01Icon : ArrowRight01Icon}
                          size={12}
                        />
                      </button>
                    )}
                    {(status !== 'done' || showDone) &&
                      rows.map((job) => (
                        <AutomationRow
                          job={job}
                          key={job.id}
                          current={job.id === current?.id}
                          select={select}
                        />
                      ))}
                  </section>
                );
              })}
            </div>
          </nav>
          {current && (
            <AutomationDetail
              key={current.id}
              job={current}
              project={multi ? projectName(current.directory) : undefined}
              openSession={openSession}
              draft={start}
              busy={busy}
              running={
                busy && change.variables?.id === current.id && change.variables.operation === 'run'
              }
              error={!dialog && change.variables?.id === current.id ? failure : null}
              mutate={(operation) => change.mutate({ id: current.id, operation })}
              edit={editable ? () => setDialog({ kind: 'edit', job: current }) : undefined}
              remove={() => setDialog({ kind: 'delete', job: current })}
            />
          )}
        </div>
      )}
      {dialog?.kind === 'delete' && (
        <Dialog title="Delete automation" busy={busy} onClose={close}>
          <p className="message-note">Delete “{dialog.job.name}”? It will not fire again.</p>
          {failure}
          <div className="dialog-actions">
            <Button disabled={busy} variant="ghost" onClick={close}>
              Cancel
            </Button>
            <Button
              className="auto-danger"
              variant="secondary"
              disabled={busy}
              onClick={() => change.mutate({ id: dialog.job.id, operation: 'delete' })}
            >
              Delete
            </Button>
          </div>
        </Dialog>
      )}
      {dialog?.kind === 'edit' && (
        <EditAutomation
          job={dialog.job}
          close={close}
          saving={busy}
          error={failure}
          save={(operation) => change.mutate({ id: dialog.job.id, operation })}
        />
      )}
      {replacement && (
        <Dialog title="Replace unsent draft?" onClose={() => setReplacement(undefined)}>
          <p className="message-note">
            This replaces the text and attachments in your unsent thread.
          </p>
          <div className="dialog-actions">
            <Button variant="ghost" onClick={() => setReplacement(undefined)}>
              Cancel
            </Button>
            <Button
              onClick={() => {
                const store = drafts.getState();
                store.acknowledge(store.capture(NEW_CHAT_DRAFT));
                draft(replacement.directory, replacement.text);
              }}
            >
              Replace draft
            </Button>
          </div>
        </Dialog>
      )}
    </div>
  );
}
