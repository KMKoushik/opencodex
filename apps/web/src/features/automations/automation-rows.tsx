import { ArrowRight01Icon } from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import type { AutomationSummary } from '@opencodex/contracts';
import { outcomeLabel } from './navigation';
import { NextRun } from './timing';
import './automation-rows.css';

export function AutomationRows({
  items,
  onOpen,
}: {
  items: AutomationSummary[];
  onOpen: (id: string) => void;
}) {
  return (
    <ul className="activity-list" aria-label="Chat automations">
      {items.map((job) => {
        const result = outcomeLabel(job, false);
        return (
          <li key={job.id}>
            <button
              type="button"
              className="activity-row automation-row"
              data-tooltip={`${job.name} · ${job.schedule} · ${result}`}
              onClick={() => onOpen(job.id)}
            >
              <span
                role="img"
                aria-label={`Last result: ${result}`}
                data-outcome={job.lastOutcome ?? 'none'}
              />
              <span className="automation-row-info">
                <span className="truncate">{job.name}</span>
                <span className="truncate">{job.schedule}</span>
              </span>
              <NextRun job={job} />
              <HugeiconsIcon
                icon={ArrowRight01Icon}
                size={14}
                className="activity-row-open"
                aria-hidden="true"
              />
            </button>
          </li>
        );
      })}
    </ul>
  );
}
