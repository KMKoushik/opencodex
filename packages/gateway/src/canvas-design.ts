/**
 * Suggestions for canvas_check from the page's source: the patterns that most often make a
 * generated page look generated. They're notes for the agent to weigh, never failures.
 */
export function designNotes(html: string): string[] {
  const notes: string[] = [];
  const count = (pattern: RegExp) => html.match(pattern)?.length ?? 0;

  const stripes = [
    ...html.matchAll(
      /border-(?:left|right|inline-start|inline-end)\s*:\s*(\d+(?:\.\d+)?)px\s+solid/gi,
    ),
  ].filter((match) => Number(match[1]) >= 2).length;
  if (stripes)
    notes.push(
      `${stripes} rule${stripes > 1 ? 's draw' : ' draws'} a colored stripe down one side (\`border-left: 3px solid …\`). Mark status once, with an \`oc-status\` dot or a colored number, and keep rows and cards plain.`,
    );

  const sizes = [
    ...html.matchAll(/font-size\s*:\s*(\d+(?:\.\d+)?)px/gi),
    ...html.matchAll(/font-size="(\d+(?:\.\d+)?)"/gi),
  ].map((match) => Number(match[1]));
  const tiny = sizes.filter((size) => size < 12).length;
  if (tiny)
    notes.push(
      `${tiny} font size${tiny > 1 ? 's are' : ' is'} under 12px. Body text is 14px, secondary text 13px, and nothing goes below 12px, chart labels included.`,
    );
  const distinct = new Set(sizes).size;
  if (distinct > 7)
    notes.push(
      `The page uses ${distinct} font sizes. Stick to the kit's scale (\`--text-xs\` to \`--text-2xl\`: 12, 13, 14, 16, 19, 24px).`,
    );

  const labels = count(/<(b|strong)>[^<]{1,40}:\s*<\/\1>/gi);
  if (labels >= 3)
    notes.push(
      `${labels} paragraphs open with a bold label ("Impact:", "Fix:"). Give the item a title and write plain sentences, or put facts in an \`oc-kv\` list.`,
    );

  const caps = count(/text-transform\s*:\s*uppercase/gi);
  if (caps)
    notes.push(
      'ALL-CAPS text (`text-transform: uppercase`) reads as a template label. Use sentence case.',
    );

  const gradients = count(/(?:linear|radial|conic)-gradient\(/gi);
  const shadows = [...html.matchAll(/box-shadow\s*:\s*([^;}"]+)/gi)].filter(
    (match) => !/^\s*none\b/i.test(match[1]!),
  ).length;
  if (gradients + shadows)
    notes.push(
      `${[gradients && `${gradients} gradient${gradients > 1 ? 's' : ''}`, shadows && `${shadows} shadow${shadows > 1 ? 's' : ''}`].filter(Boolean).join(' and ')}: keep surfaces flat, and use a gradient only when it shows data.`,
    );

  const radii = new Set(
    [...html.matchAll(/border-radius\s*:\s*(\d+(?:\.\d+)?)px/gi)].map((match) => match[1]),
  ).size;
  if (radii > 4)
    notes.push(
      `${radii} different corner radii. Use \`--radius\` (10px) for surfaces and \`--radius-sm\` (6px) for small things.`,
    );

  return notes;
}
