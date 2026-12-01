import { useContext, type ReactNode } from 'react';
import { BubbleChatIcon, SourceCodeIcon } from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import { FileLinkContext } from '../workbench/file-link-context';
import { SESSION_LINK } from '@opencodex/contracts';
import { CANVAS_LINK } from '@opencodex/contracts/canvas';
import { CanvasLink } from '../canvas/canvas-card';
import { CanvasSessionContext } from '../canvas/canvas-context';

export function MarkdownLink({ href, children }: { href?: string; children?: ReactNode }) {
  const openFile = useContext(FileLinkContext);
  const openSession = useContext(CanvasSessionContext);
  const canvas = href ? CANVAS_LINK.exec(href) : null;
  if (canvas) return <CanvasLink id={canvas[1]!}>{children}</CanvasLink>;
  const thread = href ? SESSION_LINK.exec(href) : null;
  if (thread)
    return (
      <a
        href={href}
        className="file-link"
        onClick={(event) => {
          event.preventDefault();
          openSession?.(thread[1]!);
        }}
      >
        <HugeiconsIcon icon={BubbleChatIcon} size={13} />
        {children}
      </a>
    );
  const local = Boolean(href) && !/^([a-z][a-z\d+.-]*:|#)/i.test(href!);
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      className={local ? 'file-link' : undefined}
      onClick={(event) => {
        if (href && openFile?.(href, event)) event.preventDefault();
      }}
      onAuxClick={(event) => {
        if (event.button === 1 && href && openFile?.(href)) event.preventDefault();
      }}
    >
      {local && <HugeiconsIcon icon={SourceCodeIcon} size={13} />}
      {children}
    </a>
  );
}
