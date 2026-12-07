import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { Button } from '../../components/ui/button';
import { api } from '../../lib/api';
import { SettingsGroup, SettingsRow } from '../settings/settings-layout';
import { InstructionsDialog } from './instructions-dialog';

const queryKey = ['global-instructions'] as const;

/** Settings → General → Instructions: OpenCode's global AGENTS.md, for every chat. */
export function GlobalInstructionsSettings() {
  const [editing, setEditing] = useState(false);
  const saved = useQuery({ queryKey, queryFn: ({ signal }) => api.globalInstructions(signal) });
  const summary = saved.isError
    ? saved.error.message
    : saved.data
      ? saved.data.text
        ? `${saved.data.text
            .split('\n')
            .find((line) => line.trim())
            ?.trim()}`
        : 'None yet.'
      : 'Loading…';
  return (
    <SettingsGroup title="Instructions">
      <SettingsRow
        label="All chats"
        description={
          <span className={saved.isError ? 'text-error' : 'settings-instructions-summary'}>
            {summary}
          </span>
        }
      >
        <Button variant="secondary" size="sm" onClick={() => setEditing(true)}>
          Edit
        </Button>
      </SettingsRow>
      {editing && (
        <InstructionsDialog
          title="Instructions for all chats"
          label="Instructions for all chats"
          description={
            <>
              Sent with every chat in every project, including subagents and apps, on desktop and
              iPhone. They're saved in OpenCode's global AGENTS.md
              {saved.data?.path ? (
                <>
                  {' '}
                  (<code>{saved.data.path.replace(/^\/(?:Users|home)\/[^/]+/, '~')}</code>)
                </>
              ) : null}
              ; project instructions and a repo's AGENTS.md add to them.
            </>
          }
          queryKey={queryKey}
          load={api.globalInstructions}
          save={api.saveGlobalInstructions}
          onClose={() => setEditing(false)}
        />
      )}
    </SettingsGroup>
  );
}
