import { useSyncExternalStore } from 'react';
import type { AutomationRow } from '@opencodex/contracts';
import { localDate } from './navigation';

const listeners = new Set<() => void>();
let timer: number | undefined;
function refresh() {
  window.clearInterval(timer);
  if (!document.hidden && listeners.size) {
    for (const notify of listeners) notify();
    timer = window.setInterval(() => {
      for (const notify of listeners) notify();
    }, 10_000);
  }
}
function subscribe(notify: () => void) {
  listeners.add(notify);
  if (listeners.size === 1) {
    document.addEventListener('visibilitychange', refresh);
    refresh();
  }
  return () => {
    listeners.delete(notify);
    if (!listeners.size) {
      document.removeEventListener('visibilitychange', refresh);
      window.clearInterval(timer);
    }
  };
}

const clock = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const day = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });
function shortDate(at: number, inline = false) {
  const today = new Date(at).toDateString() === new Date().toDateString();
  return `${today ? (inline ? 'today at' : 'Today,') : `${day.format(at)},`} ${clock.format(at)}`;
}
export function Stamp({ at, inline = false }: { at: number; inline?: boolean }) {
  const label = useSyncExternalStore(subscribe, () => shortDate(at, inline));
  return (
    <time dateTime={new Date(at).toISOString()} title={localDate(at)}>
      {label}
    </time>
  );
}
function distance(ms: number) {
  const mins = Math.floor(ms / 60000);
  if (mins < 1) return '<1m';
  if (mins < 60) return `${mins}m`;
  if (mins < 1440) return `${Math.floor(mins / 60)}h${mins % 60 ? ` ${mins % 60}m` : ''}`;
  const hours = Math.floor((mins % 1440) / 60);
  return `${Math.floor(mins / 1440)}d${hours ? ` ${hours}h` : ''}`;
}
type Timing = Pick<AutomationRow, 'nextDueAt' | 'expires' | 'status' | 'running'> & {
  trigger?: AutomationRow['trigger'];
};
function nextLabel(job: Timing) {
  if (job.running) return 'Running now';
  if (job.status === 'paused') return 'Paused';
  if (job.status === 'done') return 'Completed';
  const now = Date.now();
  if (job.expires && job.expires <= now) return 'Expired';
  if (job.trigger?.type === 'event') return 'Listening';
  if (!job.nextDueAt) return 'Waiting';
  if (job.expires && job.nextDueAt > job.expires) return 'Ends before next run';
  const ms = job.nextDueAt - now;
  if (ms > 0) return `In ${distance(ms)}`;
  if (ms > -30000) return 'Due now';
  return `Overdue by ${distance(-ms)}`;
}
export function NextRun({ job, detail = false }: { job: Timing; detail?: boolean }) {
  const label = useSyncExternalStore(subscribe, () => nextLabel(job));
  const overdue = label.startsWith('Overdue');
  const at = label === 'Expired' || label === 'Ends before next run' ? undefined : job.nextDueAt;
  return (
    <span
      className="auto-next"
      data-tone={overdue ? 'warning' : job.running ? 'success' : undefined}
      title={at ? localDate(at) : undefined}
    >
      {label}
      {!detail && at && job.trigger && job.trigger.type !== 'at' && !job.running && !overdue && (
        <small>{clock.format(at)}</small>
      )}
      {detail && at && job.status === 'active' && !job.running && (
        <span className="auto-muted">
          {' '}
          · <Stamp at={at} />
          {overdue ? ' · Waiting for OpenCode to start the run.' : ''}
        </span>
      )}
    </span>
  );
}
