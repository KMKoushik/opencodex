import { createContext } from 'react';
import type { Automation } from '@opencodex/contracts';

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
export function triggerLabel(job: Automation) {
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

const relative = new Intl.RelativeTimeFormat('en');
export function relativeTime(at: number) {
  const minutes = (at - Date.now()) / 60_000;
  if (Math.abs(minutes) < 1) return minutes > 0 ? 'in less than a minute' : 'just now';
  const unit = Math.abs(minutes) < 60 ? 'minute' : Math.abs(minutes) < 1440 ? 'hour' : 'day';
  return relative.format(Math.round(minutes / { minute: 1, hour: 60, day: 1440 }[unit]), unit);
}
