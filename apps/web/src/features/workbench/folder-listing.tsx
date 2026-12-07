import { useMemo } from 'react';
import { File01Icon, Folder01Icon, Image01Icon } from '@hugeicons/core-free-icons';
import { HugeiconsIcon } from '@hugeicons/react';
import type { WorkspaceFile } from '@opencodex/contracts';

type Folder = Extract<WorkspaceFile, { kind: 'directory' }>;

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
const IMAGE = /\.(?:png|jpe?g|gif|webp|avif|svg|heic|bmp|ico)$/i;

/** A folder a chat link pointed at: its entries, each opening like a file link. */
export function FolderListing({
  directory,
  path,
  folder,
  onOpen,
}: {
  directory: string;
  path: string;
  folder: Folder;
  onOpen: (href: string) => boolean;
}) {
  const entries = useMemo(
    () =>
      folder.entries
        .map((entry) => ({ ...entry, name: entry.path.split('/').pop() || entry.path }))
        .sort(
          (a, b) =>
            Number(b.type === 'directory') - Number(a.type === 'directory') ||
            collator.compare(a.name, b.name),
        ),
    [folder.entries],
  );
  const name = path.split('/').filter(Boolean).pop() ?? path;
  const folders = entries.filter((entry) => entry.type === 'directory').length;
  const files = entries.length - folders;
  const counts = [
    folders && `${folders.toLocaleString()} folder${folders === 1 ? '' : 's'}`,
    files && `${files.toLocaleString()} file${files === 1 ? '' : 's'}`,
  ].filter(Boolean);
  return (
    <section className="wb-folder" aria-label={`Folder ${name}`}>
      <header className="wb-folder-header">
        <HugeiconsIcon icon={Folder01Icon} size={16} />
        <h3>{name}</h3>
        <span>
          {counts.join(', ') || 'Empty folder'}
          {folder.truncated && ' (first 1,000 shown)'}
        </span>
      </header>
      <ul className="wb-folder-list">
        {entries.map((entry) => (
          <li key={entry.path}>
            <button
              type="button"
              title={entry.path}
              onClick={() => onOpen(`${directory.replace(/\/$/, '')}/${entry.path}`)}
            >
              <HugeiconsIcon
                icon={
                  entry.type === 'directory'
                    ? Folder01Icon
                    : IMAGE.test(entry.name)
                      ? Image01Icon
                      : File01Icon
                }
                size={15}
              />
              <span>{entry.name}</span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
