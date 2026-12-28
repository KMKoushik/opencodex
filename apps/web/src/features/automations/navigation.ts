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
export function triggerLabel(job: Automation | AutomationRow) {
  const { trigger, tz, schedule } = job;
  if (trigger.type === 'at') {
    const at =
      job.nextDueAt ?? (/(Z|[+-]\d\d:\d\d)$/.test(trigger.at) ? Date.parse(trigger.at) : NaN);
    return Number.isFinite(at) ? `Once, ${localDate(at)}` : `${schedule} ${tz}`;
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
