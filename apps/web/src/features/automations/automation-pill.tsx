import { useContext, useId } from 'react';
import { useQuery } from '@tanstack/react-query';
import { Clock01Icon } from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import { api, GatewayRequestError } from '../../lib/api';
import { Button } from '../../components/ui/button';
import { AutomationNavigation, relativeTime } from './navigation';
import './automation-pill.css';

export function AutomationPill({ sessionID }: { sessionID: string }) {
  const open = useContext(AutomationNavigation);
  const id = useId();
  const jobs = useQuery({
    queryKey: ['automations', 'session', sessionID],
    enabled: Boolean(open),
    queryFn: ({ signal }) => api.sessionAutomations(sessionID, signal),
    staleTime: 5_000,
    retry: false,
    refetchInterval: ({ state }) =>
      state.error instanceof GatewayRequestError && state.error.status === 422 ? false : 30_000,
  });
  if (!open || !jobs.data?.length) return null;
  const count = jobs.data.length;
  return (
    <div className="automation-pill">
      <Button variant="secondary" size="sm" popoverTarget={id}>
        <HugeiconsIcon icon={Clock01Icon} size={14} />
        {count} {count === 1 ? 'automation' : 'automations'}
      </Button>
      <div id={id} popover="auto" className="automation-menu">
        {jobs.data.map((job) => (
          <button key={job.id} onClick={() => open(job.id)}>
            <HugeiconsIcon icon={Clock01Icon} size={14} />
            <span className="truncate">{job.name}</span>
            <small>
              {job.running
                ? 'Running'
                : job.status === 'paused'
                  ? 'Paused'
                  : job.nextDueAt
                    ? `next run ${relativeTime(job.nextDueAt)}`
                    : job.schedule}
            </small>
          </button>
        ))}
      </div>
    </div>
  );
}
