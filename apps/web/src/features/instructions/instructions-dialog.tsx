import { useRef, useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { INSTRUCTIONS_MAX } from '@opencodex/contracts';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';

type Instructions = { text: string };

/** Edits instructions the gateway keeps: a project's own, or the ones for every chat. */
export function InstructionsDialog<T extends Instructions>({
  title,
  label,
  description,
  queryKey,
  load,
  save: write,
  onClose,
}: {
  title: string;
  /** The textarea's accessible name. */
  label: string;
  description: ReactNode;
  queryKey: readonly unknown[];
  load: (signal: AbortSignal) => Promise<T>;
  save: (text: string) => Promise<T>;
  onClose: () => void;
}) {
  const client = useQueryClient();
  const saved = useQuery({ queryKey, queryFn: ({ signal }) => load(signal) });
  // Unset until the user types, so the loaded text shows without copying it into state.
  const [draft, setDraft] = useState<string>();
  const text = draft ?? saved.data?.text ?? '';
  const textarea = useRef<HTMLTextAreaElement>(null);
  const save = useMutation({
    mutationFn: () => write(text),
    onSuccess: (result) => {
      client.setQueryData(queryKey, result);
      onClose();
    },
  });
  const nearLimit = text.length > INSTRUCTIONS_MAX * 0.9;
  return (
    <Dialog
      title={title}
      onClose={onClose}
      busy={save.isPending}
      initialFocus={textarea}
      className="instructions-dialog"
    >
      <form
        className="instructions"
        onSubmit={(event) => {
          event.preventDefault();
          if (saved.isSuccess && !save.isPending) save.mutate();
        }}
      >
        <p className="instructions-description">{description}</p>
        {saved.isError ? (
          <div className="instructions-error" role="alert">
            <p className="text-error">{saved.error.message}</p>
            <Button variant="secondary" size="sm" onClick={() => void saved.refetch()}>
              Retry
            </Button>
          </div>
        ) : (
          <textarea
            ref={textarea}
            name="instructions"
            aria-label={label}
            placeholder={
              saved.isPending
                ? 'Loading…'
                : 'For example: Use pnpm, not npm. Run pnpm test before saying a change works. Ask before touching the database schema.'
            }
            value={text}
            maxLength={INSTRUCTIONS_MAX}
            disabled={!saved.isSuccess || save.isPending}
            spellCheck
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
                event.preventDefault();
                event.currentTarget.form?.requestSubmit();
              }
            }}
          />
        )}
        <p className="instructions-hint">
          {nearLimit
            ? `${text.length.toLocaleString()} of ${INSTRUCTIONS_MAX.toLocaleString()} characters.`
            : 'Open chats use the new instructions from their next message.'}
        </p>
        {save.error && (
          <p className="text-error" role="alert">
            {save.error.message}
          </p>
        )}
        <footer className="dialog-actions">
          <Button variant="secondary" onClick={onClose} disabled={save.isPending}>
            Cancel
          </Button>
          <Button type="submit" disabled={!saved.isSuccess || save.isPending}>
            {save.isPending ? 'Saving…' : 'Save'}
          </Button>
        </footer>
      </form>
    </Dialog>
  );
}
