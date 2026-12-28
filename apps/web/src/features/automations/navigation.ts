import { createContext } from 'react';
import type { Automation, AutomationRow, AutomationSummary } from '@opencodex/contracts';
import { api } from '../../lib/api';

export function actionBody(action: Automation['action']) {
  return action.type === 'code'
    ? action.code
    : action.type === 'shell'
      ? action.command
      : action.prompt;
}

export const AutomationNavigation = createContext<((id: string) => void) | null>(null);
export const automationExample = '/automation Summarize open PRs every weekday at 9 AM';

const localZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
const clock = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
export const localDate = (at: number) => clock.format(at);
export const projectName = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
export const sessionQuery = (id: string) => ({
  queryKey: ['chat', id, 'info'],
  queryFn: ({ signal }: { signal: AbortSignal }) => api.session(id, signal),
  staleTime: 60_000,
  retry: false,
  select: (session: Awaited<ReturnType<typeof api.session>>) => session.title || 'Untitled chat',
});
// Completed one-shots lose nextDueAt. A bare wall time still belongs to the
// automation's time zone, which can differ from both the viewer and the server.
export function onceAt(job: Automation | AutomationRow) {
  if (job.trigger.type !== 'at') return;
  if (job.nextDueAt != null) return job.nextDueAt;
  const { at, tz = job.tz } = job.trigger;
  if (/(Z|[+-]\d\d:?\d\d)$/i.test(at)) return Date.parse(at);
  const utc = Date.parse(`${at}Z`);
  if (!Number.isFinite(utc) || tz === 'UTC') return utc;
  try {
    const zone = new Intl.DateTimeFormat('en', { timeZone: tz, timeZoneName: 'longOffset' });
    const resolve = (time: number) => {
      const offset = zone.formatToParts(time).find((part) => part.type === 'timeZoneName')?.value;
      return Date.parse(at + (offset?.slice(3) || 'Z'));
    };
    // Recheck the offset at the resolved instant in case a DST change intervened.
    return resolve(resolve(utc));
  } catch {
    return;
  }
}

export function triggerLabel(job: Automation | AutomationRow) {
  const { trigger, tz, schedule } = job;
  if (trigger.type === 'at') {
    const at = onceAt(job);
    return at != null && Number.isFinite(at) ? `Once, ${localDate(at)}` : `${schedule} ${tz}`;
  }
  return trigger.type === 'cron' && tz !== localZone && !/^Every \d+ minutes$/.test(schedule)
    ? `${schedule} ${tz}`
    : schedule;
}

export function outcomeLabel(job: AutomationSummary, prompt: boolean) {
  switch (job.lastOutcome) {
    case 'fired':
      return prompt ? 'Prompt sent' : 'Succeeded';
    case 'failed':
      return 'Failed';
    case 'skipped':
      return 'Skipped';
    case 'late':
      return 'Ran late';
    case 'expired':
      return 'Expired';
    case 'disabled':
      return 'Disabled';
    default:
      return 'No runs yet';
  }
}
