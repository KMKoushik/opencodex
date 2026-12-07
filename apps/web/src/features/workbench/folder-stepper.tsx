import { useEffect, useMemo } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ArrowLeft01Icon, ArrowRight01Icon } from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import { Button } from '../../components/ui/button';
import { api } from '../../lib/api';

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

/** Images, video and PDFs step through their folder like Preview; other files only when browsed. */
export const MEDIA = /\.(?:png|jpe?g|gif|webp|avif|svg|heic|bmp|ico|mp4|m4v|mov|webm|pdf)$/i;

/**
 * Previous and next file in the open file's folder, in the folder listing's order, with
 * ← and → when focus isn't in a text field.
 */
export function FolderStepper({
  directory,
  path,
  active,
  onStep,
}: {
  directory: string;
  path: string;
  active: boolean;
  onStep: (path: string) => void;
}) {
  const slash = path.lastIndexOf('/');
  const parent = slash < 0 ? '' : path.slice(0, slash);
  // The tree's own query, so an expanded folder costs nothing more.
  const listing = useQuery({
    queryKey: ['workspace', 'files', directory, parent, ''],
    queryFn: ({ signal }) => api.files(directory, parent, '', signal),
    enabled: active,
    staleTime: 10_000,
    gcTime: 30_000,
  });
  const files = useMemo(
    () =>
      (listing.data ?? [])
        .filter((entry) => entry.type === 'file')
        .map((entry) => entry.path)
        .sort((a, b) => collator.compare(a.split('/').pop()!, b.split('/').pop()!)),
    [listing.data],
  );
  const index = files.indexOf(path);
  const previous = index > 0 ? files[index - 1] : undefined;
  const next = index >= 0 ? files[index + 1] : undefined;

  useEffect(() => {
    if (!active || index < 0) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
      if (
        event.defaultPrevented ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey
      )
        return;
      const target = event.target as HTMLElement;
      if (
        target !== document.body &&
        (!target.closest?.('.wb-document') ||
          target.closest('input, textarea, select, [contenteditable="true"], [role="tablist"]'))
      )
        return;
      const to = event.key === 'ArrowLeft' ? previous : next;
      if (!to) return;
      event.preventDefault();
      onStep(to);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [active, index, previous, next, onStep]);

  if (index < 0 || files.length < 2) return null;
  return (
    <div className="wb-stepper" role="group" aria-label="Files in this folder">
      <Button
        variant="ghost"
        size="icon"
        aria-label="Previous file (←)"
        title="Previous file (←)"
        disabled={!previous}
        onClick={() => previous && onStep(previous)}
      >
        <HugeiconsIcon icon={ArrowLeft01Icon} size={16} />
      </Button>
      <span aria-live="polite">
        {(index + 1).toLocaleString()} of {files.length.toLocaleString()}
      </span>
      <Button
        variant="ghost"
        size="icon"
        aria-label="Next file (→)"
        title="Next file (→)"
        disabled={!next}
        onClick={() => next && onStep(next)}
      >
        <HugeiconsIcon icon={ArrowRight01Icon} size={16} />
      </Button>
    </div>
  );
}
