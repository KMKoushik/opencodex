import { memo, type ReactNode } from 'react';
import { javascriptLanguage } from '@codemirror/lang-javascript';
import { jsonLanguage } from '@codemirror/lang-json';
import { highlightTree, tagHighlighter, tags } from '@lezer/highlight';

const colors = tagHighlighter([
  { tag: tags.keyword, class: 'auto-keyword' },
  { tag: tags.string, class: 'auto-string' },
  { tag: tags.comment, class: 'auto-comment' },
]);

export default memo(function Script({ text, json }: { text: string; json: boolean }) {
  if (text.length > 50_000) return text;
  const tree = (json ? jsonLanguage : javascriptLanguage).parser.parse(text);
  let offset = 0;
  const parts: ReactNode[] = [];
  highlightTree(tree, colors, (from, to, cls) => {
    parts.push(
      text.slice(offset, from),
      <span key={from} className={cls}>
        {text.slice(from, to)}
      </span>,
    );
    offset = to;
  });
  return (
    <>
      {parts}
      {text.slice(offset)}
    </>
  );
});
