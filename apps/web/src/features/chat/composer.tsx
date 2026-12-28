import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from 'react';
import { useStore } from 'zustand';
import { ArrowUp02Icon, PlusSignIcon, StopIcon } from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import { Button } from '../../components/ui/button';
import { automationExample } from '../automations/navigation';
import { AutomationPill } from '../automations/automation-pill';
import { useCommand } from '../shortcuts/use-command';
import { shortcutProps } from '../shortcuts/commands';
import { useDraftStore } from './draft-context';
import { EMPTY_ATTACHMENTS } from './attachments';
import { ComposerAttachments } from './composer-attachments';
import { ComposerComments } from './composer-comments';
import { localCommands, matchSlashCommands, useSlashCommands } from './slash-commands';
import { useTypeToCompose } from './use-type-to-compose';
import { EMPTY_MENTIONS, mentionQuery } from './mentions';
import { MentionHighlight, MentionMenu } from './mention-menu';
import { useMentionOptions, type MentionOption } from './mention-options';
import './slash-commands.css';

export function Composer({
  sessionID,
  onSend,
  sending,
  ready,
  running,
  stopping,
  onStop,
  controls,
  directory,
  shortcuts = true,
  hiddenCommands,
  focusRequest,
  onFocusHandled,
  placeholder = 'Ask anything, or describe what to build',
}: {
  sessionID: string;
  onSend: () => Promise<unknown>;
  sending: boolean;
  ready: boolean;
  running: boolean;
  stopping: boolean;
  onStop: () => void;
  controls: ReactNode;
  directory?: string;
  /** The main composer owns the app-wide focus and stop shortcuts. */
  shortcuts?: boolean;
  /** Local commands this composer's chat can't run, left out of the slash menu. */
  hiddenCommands?: ReadonlySet<string>;
  focusRequest?: number;
  onFocusHandled?: () => void;
  placeholder?: string;
}) {
  const store = useDraftStore();
  const draft = useStore(store, (state) => state.drafts[sessionID]?.text ?? '');
  const attachments = useStore(
    store,
    (state) => state.drafts[sessionID]?.attachments ?? EMPTY_ATTACHMENTS,
  );
  const [attachmentError, setAttachmentError] = useState<string>();
  const commentCount = useStore(store, (state) => state.drafts[sessionID]?.comments?.length ?? 0);
  const mentions = useStore(store, (state) => state.drafts[sessionID]?.mentions ?? EMPTY_MENTIONS);
  const [dragging, setDragging] = useState(false);
  const dragDepth = useRef(0);
  const fileInput = useRef<HTMLInputElement>(null);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const highlight = useRef<HTMLDivElement>(null);
  const pendingCaret = useRef<number>(undefined);
  useLayoutEffect(() => {
    if (focusRequest === undefined) return;
    textarea.current?.focus({ preventScroll: true });
    if (textarea.current?.value === automationExample)
      textarea.current.setSelectionRange('/automation '.length, automationExample.length);
    onFocusHandled?.();
  }, [focusRequest, onFocusHandled]);
  useTypeToCompose(textarea, sessionID);
  const [commandIndex, setCommandIndex] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const [focused, setFocused] = useState(false);
  const commandQuery = useSlashCommands(directory, focused && draft.startsWith('/'));
  const commandSearch = /^\/[^\s/]*$/.test(draft) && focused && !dismissed;
  const available = commandQuery.data ?? localCommands;
  const commands = commandSearch
    ? matchSlashCommands(
        hiddenCommands ? available.filter((item) => !hiddenCommands.has(item.name)) : available,
        draft.slice(1),
      )
    : [];
  // A collapsed caret only; -1 while text is selected.
  const [caret, setCaret] = useState(0);
  const mention =
    focused && !dismissed && !commandSearch
      ? mentionQuery(draft, Math.min(caret, draft.length))
      : undefined;
  const mentionMenu = useMentionOptions(directory, sessionID, mention?.query);
  const mentionList = useId();
  const menuLength = commandSearch ? commands.length : mention ? mentionMenu.options.length : 0;
  const activeCommand = Math.min(commandIndex, Math.max(0, menuLength - 1));
  const activeOption = commandSearch
    ? `slash-command-${activeCommand}`
    : `${mentionList}-${activeCommand}`;
  function chooseCommand(name: string) {
    store.getState().editText(sessionID, `/${name} `);
    setDismissed(true);
    textarea.current?.focus();
  }
  function chooseMention(option: MentionOption) {
    if (!mention) return;
    const after = draft.slice(caret);
    const inserted = `${option.mention.token} `;
    store
      .getState()
      .mention(
        sessionID,
        draft.slice(0, mention.start) + inserted + (after.startsWith(' ') ? after.slice(1) : after),
        option.mention,
      );
    pendingCaret.current = mention.start + inserted.length;
    setCommandIndex(0);
    textarea.current?.focus();
  }
  useLayoutEffect(() => {
    const position = pendingCaret.current;
    if (position === undefined || !textarea.current) return;
    pendingCaret.current = undefined;
    textarea.current.setSelectionRange(position, position);
    setCaret(position);
  }, [draft]);
  const hasContent = Boolean(draft.trim() || attachments.length || commentCount);
  const removeAttachment = useCallback(
    (id: string) => {
      store.getState().removeAttachment(sessionID, id);
      setAttachmentError(undefined);
      textarea.current?.focus();
    },
    [store, sessionID],
  );
  function attach(files: File[]) {
    setAttachmentError(store.getState().attach(sessionID, files));
    textarea.current?.focus();
  }
  useEffect(() => {
    // A missed drop should never navigate the browser away from an unsent draft.
    const preventFileNavigation = (event: DragEvent) => {
      if (event.dataTransfer?.types.includes('Files')) event.preventDefault();
      if (event.type === 'drop' || event.type === 'dragend') {
        dragDepth.current = 0;
        setDragging(false);
      }
    };
    window.addEventListener('dragover', preventFileNavigation);
    window.addEventListener('drop', preventFileNavigation);
    window.addEventListener('dragend', preventFileNavigation);
    return () => {
      window.removeEventListener('dragover', preventFileNavigation);
      window.removeEventListener('drop', preventFileNavigation);
      window.removeEventListener('dragend', preventFileNavigation);
    };
  }, []);
  useCommand('composer.focus', shortcuts ? () => textarea.current?.focus() : undefined);
  useCommand('chat.stop', shortcuts && running && !stopping ? onStop : undefined);
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!hasContent || sending || !ready) return;
    try {
      await onSend();
      textarea.current?.focus();
    } catch {
      // The mutation renders the error. Keep the draft for an explicit retry.
    }
  }
  return (
    <>
      {shortcuts && sessionID.startsWith('ses_') && <AutomationPill sessionID={sessionID} />}
      <ComposerComments sessionID={sessionID} />
      <form
        className="composer"
        data-dragging={dragging}
        onSubmit={(event) => void submit(event)}
        onDragEnter={(event) => {
          if (!event.dataTransfer.types.includes('Files')) return;
          event.preventDefault();
          dragDepth.current++;
          setDragging(true);
        }}
        onDragOver={(event) => {
          if (!event.dataTransfer.types.includes('Files')) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = 'copy';
        }}
        onDragLeave={(event) => {
          if (!event.dataTransfer.types.includes('Files')) return;
          event.preventDefault();
          if (--dragDepth.current <= 0) {
            dragDepth.current = 0;
            setDragging(false);
          }
        }}
        onDrop={(event) => {
          if (!event.dataTransfer.types.includes('Files')) return;
          event.preventDefault();
          attach(Array.from(event.dataTransfer.files));
        }}
        onPaste={(event) => {
          const files = Array.from(event.clipboardData.files);
          if (!files.length) return;
          event.preventDefault();
          attach(files);
          const text = event.clipboardData.getData('text/plain');
          if (text && event.target === textarea.current) {
            const input = textarea.current!;
            store
              .getState()
              .editText(
                sessionID,
                draft.slice(0, input.selectionStart) + text + draft.slice(input.selectionEnd),
              );
          }
        }}
      >
        {commandSearch && (
          <div
            className="slash-menu"
            id="slash-commands"
            role="listbox"
            aria-label="Slash commands"
          >
            {commands.map((command, index) => (
              <button
                type="button"
                role="option"
                id={`slash-command-${index}`}
                aria-selected={index === activeCommand}
                key={command.name}
                onMouseDown={(event) => event.preventDefault()}
                onMouseEnter={() => setCommandIndex(index)}
                onClick={() => chooseCommand(command.name)}
              >
                <span>/{command.name}</span>
                <small>{command.description}</small>
              </button>
            ))}
            {commandQuery.isPending && <p role="status">Loading project commands…</p>}
            {commandQuery.isError && (
              <button
                type="button"
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => void commandQuery.refetch()}
              >
                Could not load commands. Retry
              </button>
            )}
            {!commands.length && !commandQuery.isPending && <p>No matching commands</p>}
          </div>
        )}
        {mention && (
          <MentionMenu
            id={mentionList}
            options={mentionMenu.options}
            active={activeCommand}
            loading={mentionMenu.loading}
            failed={mentionMenu.failed}
            onRetry={mentionMenu.retry}
            onHover={setCommandIndex}
            onChoose={chooseMention}
          />
        )}
        {dragging && <div className="composer-drop-overlay">Drop files to attach</div>}
        <ComposerAttachments attachments={attachments} onRemove={removeAttachment} />
        {attachmentError && (
          <p className="attachment-error text-error" role="alert">
            {attachmentError}
          </p>
        )}
        <input
          ref={fileInput}
          type="file"
          aria-label="Attach files"
          multiple
          hidden
          onChange={(event) => {
            attach(Array.from(event.target.files ?? []));
            event.target.value = '';
          }}
        />
        <div className="composer-input">
          {mentions.length > 0 && (
            <MentionHighlight text={draft} mentions={mentions} ref={highlight} />
          )}
          <textarea
            ref={textarea}
            aria-label="Message"
            aria-controls={commandSearch ? 'slash-commands' : mention ? mentionList : undefined}
            aria-activedescendant={menuLength ? activeOption : undefined}
            onFocus={() => setFocused(true)}
            onBlur={() => setFocused(false)}
            onSelect={(event) => {
              const input = event.currentTarget;
              setCaret(input.selectionStart === input.selectionEnd ? input.selectionStart : -1);
            }}
            onScroll={(event) => {
              if (highlight.current) highlight.current.scrollTop = event.currentTarget.scrollTop;
            }}
            {...(shortcuts ? shortcutProps('composer.focus') : {})}
            placeholder={placeholder}
            rows={2}
            spellCheck
            value={draft}
            onChange={(event) => {
              setCommandIndex(0);
              setDismissed(false);
              setCaret(event.target.selectionStart);
              store.getState().editText(sessionID, event.target.value);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (commandSearch || mention) {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  setDismissed(true);
                  return;
                }
                if (
                  menuLength &&
                  ['ArrowDown', 'ArrowUp', 'Enter', 'Tab'].includes(event.key) &&
                  !event.shiftKey
                ) {
                  event.preventDefault();
                  if (event.key === 'Enter' || event.key === 'Tab') {
                    if (commandSearch) chooseCommand(commands[activeCommand]!.name);
                    else chooseMention(mentionMenu.options[activeCommand]!);
                  } else {
                    const next =
                      (activeCommand + (event.key === 'ArrowDown' ? 1 : -1) + menuLength) %
                      menuLength;
                    setCommandIndex(next);
                    document
                      .getElementById(
                        commandSearch ? `slash-command-${next}` : `${mentionList}-${next}`,
                      )
                      ?.scrollIntoView({ block: 'nearest' });
                  }
                  return;
                }
              }
              if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                event.currentTarget.form?.requestSubmit();
              }
            }}
          />
        </div>
        <div className="composer-footer">
          <Button
            variant="ghost"
            size="icon"
            aria-label="Attach files"
            title="Attach files"
            onClick={() => fileInput.current?.click()}
          >
            <HugeiconsIcon icon={PlusSignIcon} size={18} />
          </Button>
          {controls}
          {running && (
            <Button
              variant="secondary"
              size="icon"
              className="composer-stop"
              aria-label="Stop"
              {...(shortcuts ? shortcutProps('chat.stop') : { title: 'Stop' })}
              disabled={stopping}
              onClick={onStop}
            >
              <HugeiconsIcon icon={StopIcon} size={16} />
            </Button>
          )}
          <Button
            type="submit"
            size="icon"
            className="composer-send"
            aria-label="Send message"
            title="Send message"
            disabled={!hasContent || sending || !ready}
          >
            <HugeiconsIcon icon={ArrowUp02Icon} size={16} />
          </Button>
        </div>
      </form>
    </>
  );
}
