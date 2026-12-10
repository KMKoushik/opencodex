import { useEffect, useImperativeHandle, useRef, useState, type Ref, type RefObject } from 'react';
import { useIsMutating, useMutation, useQueryClient } from '@tanstack/react-query';
import { sessionLink } from '@opencodex/contracts';
import { api } from '../../lib/api';
import { cn } from '../../lib/utils';
import { useThreadFocus } from '../threads/use-thread-focus';
import { refreshSession } from './metadata';
import { downloadSessionExport, type ExportFormat } from './session-export';
import { isMac } from '../shortcuts/commands';
import './session-row.css';

export type SessionActionsHandle = {
  show: (point?: { top: number; left: number }) => void;
  dismiss: () => void;
  markDone: (onSuccess: () => void) => void;
};

export function SessionActionsMenu({
  ref,
  id,
  sessionID,
  title,
  connected,
  pinned,
  done,
  muted,
  running,
  selection,
  onPick,
  anchor,
  align = 'start',
  onOpenChange,
  className,
}: {
  ref: Ref<SessionActionsHandle>;
  id: string;
  sessionID: string;
  title: string;
  connected: boolean;
  pinned: boolean;
  done: boolean;
  muted: boolean;
  running: boolean;
  /** Set when this row is part of a multi-selection; the menu acts on the whole selection. */
  selection?: { count: number; ready: number; onDone: () => void; onClear: () => void };
  /** Starts or extends a multi-selection with this thread. */
  onPick?: () => void;
  anchor: RefObject<HTMLButtonElement | null>;
  align?: 'start' | 'end';
  onOpenChange: (open: boolean) => void;
  className?: string;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const client = useQueryClient();
  const mutationKey = ['chat', sessionID, 'unread'];
  const pending = useIsMutating({ mutationKey, exact: true }) > 0;
  const mark = useMutation({
    mutationKey,
    mutationFn: () => api.unreadSession(sessionID, { action: 'mark' }),
    retry: false,
    onSuccess: () => {
      refreshSession(client, sessionID);
      dismiss();
    },
  });
  const mute = useMutation({
    mutationKey: ['chat', sessionID, 'mute'],
    mutationFn: (next: boolean) => api.muteSession(sessionID, next),
    retry: false,
    onSuccess: () => {
      refreshSession(client, sessionID);
      dismiss();
    },
  });
  const retitle = useMutation({
    mutationKey: ['chat', sessionID, 'retitle'],
    mutationFn: () => api.sessionAction(sessionID, { action: 'regenerate-title' }),
    retry: false,
    onSuccess: () => {
      refreshSession(client, sessionID);
      dismiss();
    },
  });
  const exporting = useMutation({
    mutationFn: (format: ExportFormat) => downloadSessionExport(sessionID, title, format),
    retry: false,
    onSuccess: () => dismiss(),
  });
  const focus = useThreadFocus(sessionID);
  // "Link copied" shows briefly before the menu closes.
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState<string>();
  const copiedTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const unlisten = useRef<() => void>(undefined);
  useEffect(
    () => () => {
      unlisten.current?.();
      clearTimeout(copiedTimer.current);
    },
    [],
  );
  function close() {
    unlisten.current?.();
    if (menu.current?.matches(':popover-open')) menu.current.hidePopover();
  }
  // A right-click opens the menu on press; native light dismiss can then close it on the
  // release. Dismiss only on a new press outside the menu and its trigger. Listen from the
  // moment it opens, not after the async toggle event.
  function listen() {
    unlisten.current?.();
    const press = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!menu.current?.contains(target) && !anchor.current?.contains(target)) close();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      dismiss();
    };
    document.addEventListener('pointerdown', press, true);
    document.addEventListener('keydown', key, true);
    window.addEventListener('blur', close);
    unlisten.current = () => {
      document.removeEventListener('pointerdown', press, true);
      document.removeEventListener('keydown', key, true);
      window.removeEventListener('blur', close);
      unlisten.current = undefined;
    };
  }
  function dismiss() {
    if (!menu.current?.matches(':popover-open')) return;
    close();
    anchor.current?.focus({ preventScroll: true });
  }
  function show(point?: { top: number; left: number }) {
    if (!connected || !menu.current || !anchor.current) return;
    const rect = anchor.current.getBoundingClientRect();
    if (!menu.current.matches(':popover-open')) {
      menu.current.showPopover();
      listen();
    }
    // Layout size, not the rect: the opening animation scales the menu.
    const { offsetWidth: width, offsetHeight: height } = menu.current;
    menu.current.style.top = `${Math.max(8, Math.min(point?.top ?? rect.bottom + 4, innerHeight - height - 8))}px`;
    menu.current.style.left = `${Math.max(8, Math.min(point?.left ?? (align === 'end' ? rect.right - width : rect.left), innerWidth - width - 8))}px`;
  }
  useImperativeHandle(ref, () => ({
    dismiss,
    markDone(onSuccess) {
      if (!connected || focus.pending) return;
      if (selection) {
        if (selection.ready) selection.onDone();
        return;
      }
      if (running || done) return;
      focus.mutate('done', {
        onSuccess,
        onError: () => show(),
      });
    },
    show,
  }));
  return (
    <div
      ref={menu}
      id={id}
      className={cn('session-actions-menu', className)}
      popover="manual"
      role="menu"
      aria-label={`${title} actions`}
      data-shortcut-boundary=""
      onContextMenu={(event) => event.preventDefault()}
      onToggle={(event) => {
        if (event.target !== event.currentTarget) return;
        const open = event.newState === 'open';
        if (!open) {
          unlisten.current?.();
          clearTimeout(copiedTimer.current);
          setCopied(false);
          setCopyError(undefined);
        }
        onOpenChange(open);
        if (open) menu.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
      }}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === 'Tab') dismiss();
        const items = Array.from(
          event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'),
        );
        const index = items.indexOf(document.activeElement as HTMLButtonElement);
        const next = {
          ArrowDown: (index + 1) % items.length,
          ArrowUp: (index - 1 + items.length) % items.length,
          Home: 0,
          End: items.length - 1,
        }[event.key];
        if (next !== undefined) {
          event.preventDefault();
          items[next]?.focus();
        }
      }}
    >
      {selection ? (
        <>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || !selection.ready}
            title={selection.ready ? undefined : 'Available when the threads finish'}
            onClick={() => {
              selection.onDone();
              dismiss();
            }}
          >
            {selection.ready === selection.count
              ? `Mark ${selection.count} threads as done`
              : `Mark ${selection.ready} of ${selection.count} as done`}
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              selection.onClear();
              dismiss();
            }}
          >
            Clear selection
          </button>
        </>
      ) : (
        <>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || focus.pending}
            onClick={() => focus.mutate(pinned ? 'unpin' : 'pin', { onSuccess: dismiss })}
          >
            {pinned ? 'Unpin thread' : 'Pin thread'}
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || focus.pending || (!done && running)}
            title={!done && running ? 'Available when the thread finishes' : undefined}
            aria-keyshortcuts={
              !done && onPick ? (isMac ? 'Meta+Enter' : 'Control+Enter') : undefined
            }
            onClick={() => focus.mutate(done ? 'undone' : 'done', { onSuccess: dismiss })}
          >
            {done ? 'Mark as not done' : 'Mark as done'}
            {!done && onPick && <kbd aria-hidden>{isMac ? '⌘↵' : 'Ctrl+Enter'}</kbd>}
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || pending}
            onClick={() => mark.mutate()}
          >
            {pending ? 'Marking as unread…' : 'Mark as unread'}
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || mute.isPending}
            onClick={() => mute.mutate(!muted)}
          >
            {muted ? 'Unmute notifications' : 'Mute notifications'}
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || retitle.isPending}
            onClick={() => retitle.mutate()}
          >
            {retitle.isPending ? 'Regenerating title…' : 'Regenerate title'}
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() =>
              void navigator.clipboard.writeText(sessionLink(sessionID)).then(
                () => {
                  setCopied(true);
                  copiedTimer.current = setTimeout(dismiss, 600);
                },
                (error: unknown) =>
                  setCopyError(error instanceof Error ? error.message : String(error)),
              )
            }
          >
            {copied ? 'Link copied' : 'Copy link'}
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || exporting.isPending}
            onClick={() => exporting.mutate('markdown')}
          >
            {exporting.isPending && exporting.variables === 'markdown'
              ? 'Exporting…'
              : 'Export as Markdown'}
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!connected || exporting.isPending}
            onClick={() => exporting.mutate('json')}
          >
            {exporting.isPending && exporting.variables === 'json'
              ? 'Exporting…'
              : 'Export as JSON'}
          </button>
          {onPick && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                onPick();
                dismiss();
              }}
            >
              Select
            </button>
          )}
          {mark.isError && (
            <p className="session-actions-error" role="alert">
              Could not mark this thread as unread. {mark.error.message}
            </p>
          )}
          {mute.isError && (
            <p className="session-actions-error" role="alert">
              Could not change this thread's notifications. {mute.error.message}
            </p>
          )}
          {retitle.isError && (
            <p className="session-actions-error" role="alert">
              Could not regenerate the title. {retitle.error.message}
            </p>
          )}
          {copyError && (
            <p className="session-actions-error" role="alert">
              Could not copy the link. {copyError}
            </p>
          )}
          {exporting.isError && (
            <p className="session-actions-error" role="alert">
              Could not export this thread. {exporting.error.message}
            </p>
          )}
          {focus.isError && (
            <p className="session-actions-error" role="alert">
              Could not update this thread. {focus.error.message}
            </p>
          )}
        </>
      )}
    </div>
  );
}
