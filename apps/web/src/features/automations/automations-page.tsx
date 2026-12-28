import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Add01Icon,
  ArrowLeft01Icon,
  Clock01Icon,
  CommandLineIcon,
  Message01Icon,
  Search01Icon,
  SourceCodeIcon,
  Folder01Icon,
} from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import type { Automation, AutomationChange, AutomationRow } from '@opencodex/contracts';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Select } from '../../components/ui/select';
import { SegmentedControl } from '../../components/ui/segmented-control';
import { api, GatewayRequestError } from '../../lib/api';
import { useDraftStore } from '../chat/draft-context';
import { NEW_CHAT_DRAFT } from '../chat/draft-store';
import {
  automationExample,
  localDate,
  outcomeLabel,
  projectName,
  sessionQuery,
  triggerLabel,
} from './navigation';
import { NextRun } from './timing';
import { AutomationDetail } from './detail';
import { EditAutomation } from './edit';
import './automations.css';

const groups = ['active', 'paused', 'done'] as const;
const labels = { all: 'All', active: 'Active', paused: 'Paused', done: 'Completed' };
const icons = { prompt: Message01Icon, code: SourceCodeIcon, shell: CommandLineIcon };
const pageSize = 30;
const order = (a: AutomationRow, b: AutomationRow) =>
  groups.indexOf(a.status) - groups.indexOf(b.status) ||
  Number(!!b.running) - Number(!!a.running) ||
  (a.status === 'active' ? (a.nextDueAt ?? Infinity) - (b.nextDueAt ?? Infinity) : 0) ||
  b.time.updated - a.time.updated ||
  a.id.localeCompare(b.id);

type Props = {
  version?: string;
  selected: string;
  directory?: string;
  select: (id: string) => void;
  openSession: (id: string, messageID?: string) => Promise<void>;
  draft: (directory: string, text: string) => void;
};

function Row({
  job,
  title,
  selected,
  select,
}: {
  job: AutomationRow;
  title?: string;
  selected: boolean;
  select: Props['select'];
}) {
  const chat = job.subagent ? `${job.subagent} subagent` : title;
  const result = outcomeLabel(job, job.kind === 'prompt');
  const schedule = triggerLabel(job);
  return (
    <button
      type="button"
      className="auto-row"
      data-job={job.id}
      aria-current={selected || undefined}
      onClick={() => select(job.id)}
    >
      <HugeiconsIcon icon={icons[job.kind]} size={17} />
      <span className="auto-name">
        <strong title={job.name}>{job.name}</strong>
        <span className="auto-context" title={chat}>
          {projectName(job.directory)}
          {chat && (
            <>
              {' '}
              <span>/</span> {chat}
            </>
          )}
        </span>
        <span className="auto-schedule" title={schedule}>
          {schedule}
        </span>
      </span>
      <span className="auto-result">
        {job.status === 'active' || job.running ? (
          <NextRun job={job} />
        ) : (
          <span className="auto-count">
            {job.runCount} {job.runCount === 1 ? 'run' : 'runs'}
          </span>
        )}
        <span
          role="img"
          data-outcome={job.lastOutcome ?? 'none'}
          aria-label={`Last result: ${result}`}
          title={job.lastRunAt ? `${result} · ${localDate(job.lastRunAt)}` : result}
        />
      </span>
    </button>
  );
}

// Resolve each destination once per page. Reuse the chat cache without subscribing
// the whole overview to session invalidations while an agent is streaming.
function useTitles(jobs: AutomationRow[]) {
  const client = useQueryClient();
  const ids = Array.from(
    new Set(jobs.flatMap((job) => (job.subagent ? [] : (job.target ?? job.sessionID ?? [])))),
  ).sort();
  return useQuery({
    queryKey: ['automations', 'titles', ids],
    enabled: ids.length > 0,
    staleTime: 60_000,
    gcTime: 60_000,
    placeholderData: keepPreviousData,
    queryFn: async ({ signal }) => {
      const titles: Record<string, string> = {};
      for (let i = 0; i < ids.length; i += 4) {
        signal.throwIfAborted();
        await Promise.all(
          ids.slice(i, i + 4).map(async (id) => {
            try {
              const session = await client.fetchQuery(sessionQuery(id));
              titles[id] = session.title || 'Untitled chat';
            } catch {
              titles[id] = 'Chat unavailable';
            }
          }),
        );
      }
      return titles;
    },
  });
}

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
  const [search, setSearch] = useState('');
  const [status, setStatus] = useState<keyof typeof labels>('all');
  const [project, setProject] = useState('');
  const [limit, setLimit] = useState(pageSize);
  const [dialog, setDialog] = useState<{ kind: 'delete' | 'edit'; job: Automation }>();
  const [replacement, setReplacement] = useState<{ directory: string; text: string }>();
  const last = useRef('');
  const root = useRef<HTMLDivElement>(null);
  const [split, setSplit] = useState(false);
  useLayoutEffect(() => {
    const element = root.current!;
    const measure = () => setSplit(element.clientWidth >= 900);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const showList = split || !selected;
  const needle = query.trim().toLowerCase();
  useEffect(() => {
    if (!needle) return;
    const timeout = setTimeout(() => setSearch(needle), 250);
    return () => clearTimeout(timeout);
  }, [needle]);
  const list = useQuery({
    queryKey: ['automations', 'list', search],
    queryFn: ({ signal }) => api.automations(search, signal),
    enabled: !!version && showList,
    retry: false,
    staleTime: 0,
    gcTime: search ? 10_000 : 60_000,
    placeholderData: keepPreviousData,
    refetchInterval: ({ state }) =>
      state.error instanceof GatewayRequestError && state.error.status === 422
        ? false
        : state.data?.some((item) => item.running)
          ? 1000
          : 5000,
    refetchOnWindowFocus: true,
  });
  const jobs = useMemo(() => [...(list.data ?? [])].sort(order), [list.data]);
  const projects = useMemo(
    () => Array.from(new Set(jobs.map((job) => job.directory))).sort(),
    [jobs],
  );
  const folder = project || directory || jobs[0]?.directory;
  const command = useQuery({
    queryKey: ['workspace', 'automation-command', folder],
    queryFn: ({ signal }) => api.automationDraft(folder, signal),
    enabled: !!version && showList && list.isSuccess,
    retry: false,
    staleTime: 30_000,
  });
  const scoped = showList ? jobs.filter((job) => !project || job.directory === project) : [];
  const filtered = scoped.filter((job) => status === 'all' || status === job.status);
  const matches = (job: AutomationRow) =>
    [
      job.name,
      job.id,
      triggerLabel(job),
      job.directory,
      job.sessionID,
      job.subagent,
      job.target,
      job.kind,
      job.lastOutcome,
    ].some((value) => value?.toLowerCase().includes(needle)) ||
    (search === needle && !list.isPlaceholderData && job.matchesBody);
  const first = filtered.slice(0, limit);
  // A tray link may point beyond the first page. Include just that row and its chat.
  const linked = selected && filtered.find((job) => job.id === selected);
  if (linked && !first.includes(linked)) first.push(linked);
  const titles = useTitles(
    needle && needle === search && filtered.length > limit
      ? first.concat(filtered.slice(limit).filter(matches).slice(0, limit))
      : first,
  );
  const title = (job: AutomationRow) => titles.data?.[job.target ?? job.sessionID ?? ''];
  const entries = filtered.filter(
    (job) => !needle || matches(job) || title(job)?.toLowerCase().includes(needle),
  );
  const visible = entries.slice(0, limit);
  if (linked && entries.includes(linked) && !visible.includes(linked)) visible.push(linked);
  const id = selected || (split && visible[0] ? visible[0].id : '');
  const detail = useQuery({
    queryKey: ['automations', 'detail', id],
    queryFn: ({ signal }) => api.automation(id, signal),
    enabled: !!version && !!id,
    retry: false,
    staleTime: 0,
    refetchInterval: ({ state }) =>
      state.error instanceof GatewayRequestError && [404, 422].includes(state.error.status)
        ? false
        : state.data?.running
          ? 1000
          : 5000,
    refetchOnWindowFocus: true,
  });
  const moreChats =
    needle &&
    filtered
      .slice(limit)
      .some((job) => !job.subagent && (job.target || job.sessionID) && !title(job));
  const loaded = !!list.data;
  useLayoutEffect(() => {
    const page = root.current!;
    if (!showList) {
      page.querySelector<HTMLButtonElement>('.auto-back')?.focus();
    } else if (loaded) {
      const nav = page.querySelector<HTMLElement>('.auto-index');
      if (split) {
        if (
          document.activeElement === document.body ||
          document.activeElement === page.closest('main')
        )
          nav?.focus({ preventScroll: true });
        nav?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' });
      } else if (last.current) {
        nav?.querySelector<HTMLButtonElement>(`[data-job="${CSS.escape(last.current)}"]`)?.focus();
      }
    }
    if (selected || loaded) last.current = selected;
  }, [selected, split, showList, loaded]);
  function move(event: KeyboardEvent<HTMLElement>) {
    if (event.defaultPrevented || !['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key))
      return;
    const nav = event.currentTarget;
    const rows = Array.from(nav.querySelectorAll<HTMLButtonElement>('.auto-row'));
    const current =
      event.target === nav
        ? rows.findIndex((row) => row.ariaCurrent)
        : rows.indexOf(event.target as HTMLButtonElement);
    if (current < 0 && !(event.target instanceof HTMLInputElement && event.key === 'ArrowDown'))
      return;
    const index = { ArrowDown: current + 1, ArrowUp: current - 1, Home: 0, End: rows.length - 1 }[
      event.key
    ];
    if (index === undefined) return;
    event.preventDefault();
    const row = rows[index];
    row?.focus();
    if (split && row) select(row.dataset.job!);
  }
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
      if ('id' in result) client.setQueryData(['automations', 'detail', id], result);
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
  const create = target && (
    <Button onClick={() => start(target, automationExample)}>
      <HugeiconsIcon icon={Add01Icon} size={16} />
      New automation
    </Button>
  );
  const [major, minor] = (version ?? '').split('.').map(Number);
  const editable = Number(major) > 2 || (major === 2 && Number(minor) >= 6);
  const current = detail.data;
  const empty = list.isSuccess && !jobs.length;
  const back = !split && (
    <button type="button" className="auto-back" onClick={() => select('')}>
      <HugeiconsIcon icon={ArrowLeft01Icon} size={16} />
      Automations
    </button>
  );
  function message(snapshot: typeof list | typeof detail) {
    return (
      <div className="auto-panel">
        {snapshot === list ? <h1>Automations</h1> : null}
        <div className="auto-empty" role={snapshot.error ? 'alert' : 'status'}>
          <HugeiconsIcon icon={Clock01Icon} size={24} />
          <h2>
            {!version
              ? 'Connect to OpenCode to see automations'
              : snapshot.error
                ? 'Couldn’t load automations'
                : snapshot === list && empty
                  ? 'No automations yet'
                  : 'Loading automations…'}
          </h2>
          {version && snapshot.error && (
            <>
              <p>{snapshot.error.message}</p>
              <Button variant="secondary" onClick={() => void snapshot.refetch()}>
                Retry
              </Button>
            </>
          )}
          {version && snapshot === list && empty && (
            <>
              <p>
                Schedule a one-time reminder or a recurring check. Type <code>/automation</code> in
                a chat and describe what to do and when.
              </p>
              {create}
            </>
          )}
        </div>
      </div>
    );
  }
  function refresh(snapshot: typeof list | typeof detail) {
    return (
      snapshot.data &&
      snapshot.error && (
        <p className="auto-refresh text-error" role="alert">
          Refresh failed: {snapshot.error.message}{' '}
          <Button variant="secondary" onClick={() => void snapshot.refetch()}>
            Retry
          </Button>
        </p>
      )
    );
  }
  function resetSelection() {
    if (selected) select('');
    setLimit(pageSize);
    root.current?.querySelector('.auto-groups')?.scrollTo(0, 0);
  }
  return (
    <div
      className="automations"
      data-split={(split && (!!id || !!jobs.length)) || undefined}
      ref={root}
    >
      {showList &&
        (!version || !loaded || empty ? (
          message(list)
        ) : (
          <nav
            className="auto-panel auto-index"
            aria-label="Automations"
            tabIndex={-1}
            onKeyDown={move}
          >
            <header className="auto-title">
              <h1>Automations</h1>
              {create}
            </header>
            <div className="auto-filters">
              <SegmentedControl
                label="Status"
                value={status}
                onChange={(value) => {
                  setStatus(value);
                  resetSelection();
                }}
                options={(['all', ...groups] as const).map((value) => ({
                  value,
                  label: labels[value],
                  badge:
                    value === 'all'
                      ? scoped.length
                      : scoped.filter((job) => job.status === value).length,
                }))}
              />
              <div className="auto-tools">
                {(projects.length > 1 || project) && (
                  <Select
                    floating
                    label="Project"
                    value={project}
                    onChange={(value) => {
                      setProject(value);
                      resetSelection();
                    }}
                    options={[
                      { value: '', label: 'All projects' },
                      ...projects.map((value) => ({ value, label: projectName(value) })),
                    ]}
                    renderOption={(item) => (
                      <>
                        <HugeiconsIcon icon={Folder01Icon} size={15} />
                        <span className="truncate" title={item.value}>
                          {item.label}
                        </span>
                      </>
                    )}
                  />
                )}
                <label className="auto-search">
                  <HugeiconsIcon icon={Search01Icon} size={16} />
                  <input
                    type="search"
                    name="search"
                    aria-label="Search automations"
                    placeholder="Search"
                    value={query}
                    onChange={(e) => {
                      resetSelection();
                      setQuery(e.target.value);
                      if (!e.target.value.trim()) setSearch('');
                    }}
                  />
                </label>
              </div>
            </div>
            <div className="auto-groups scrollbar-on-hover">
              {groups.map((group) => {
                const rows = visible.filter((item) => item.status === group);
                if (!rows.length) return null;
                return (
                  <section key={group} aria-label={labels[group]}>
                    <h2>{labels[group]}</h2>
                    {rows.map((job) => (
                      <Row
                        job={job}
                        key={job.id}
                        selected={job.id === id}
                        select={select}
                        title={title(job)}
                      />
                    ))}
                  </section>
                );
              })}
              {!entries.length && (
                <div className="auto-empty" role="status">
                  <h2>
                    {search !== needle || list.isPlaceholderData || titles.isFetching
                      ? 'Searching…'
                      : moreChats
                        ? 'No matches so far'
                        : 'No matching automations'}
                  </h2>
                  <Button
                    variant="secondary"
                    onClick={() => {
                      resetSelection();
                      setProject('');
                      setQuery('');
                      setSearch('');
                      setStatus('all');
                    }}
                  >
                    Clear filters
                  </Button>
                </div>
              )}
              {(entries.length > visible.length || moreChats) && (
                <Button variant="secondary" onClick={() => setLimit(limit + pageSize)}>
                  {entries.length > visible.length ? 'Show more' : 'Search more chat titles'}
                </Button>
              )}
            </div>
            {refresh(list)}
          </nav>
        ))}
      {!id && split && version && jobs.length > 0 && (
        <div className="auto-reader">
          <div className="auto-panel">
            <div className="auto-empty">
              <HugeiconsIcon icon={Clock01Icon} size={24} />
              <h2>Select an automation to see its schedule and runs</h2>
            </div>
          </div>
        </div>
      )}
      {id && (
        <div className="auto-reader scrollbar-on-hover" key={id}>
          {back}
          {!version ||
          !current ||
          (detail.error instanceof GatewayRequestError && detail.error.status === 404) ? (
            message(detail)
          ) : (
            <>
              <AutomationDetail
                job={current}
                openSession={openSession}
                draft={start}
                busy={busy}
                running={
                  busy &&
                  change.variables?.id === current.id &&
                  change.variables.operation === 'run'
                }
                error={!dialog && change.variables?.id === current.id ? failure : null}
                mutate={(operation) => change.mutate({ id: current.id, operation })}
                edit={editable ? () => setDialog({ kind: 'edit', job: current }) : undefined}
                remove={() => setDialog({ kind: 'delete', job: current })}
              />
              {refresh(detail)}
            </>
          )}
        </div>
      )}
      {dialog?.kind === 'delete' && (
        <Dialog title="Delete automation" busy={busy} onClose={close}>
          <p className="message-note">Delete “{dialog.job.name}”? This can’t be undone.</p>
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
