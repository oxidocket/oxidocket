// SPDX-License-Identifier: MPL-2.0

// What may differ between the document on the screen and the one that is read
// back from what was saved. This is the whole list; anything else is a bug
// (randomEdits.test.js):
//   1. Empty paragraphs are places to type and are not saved.
//   2. Spaces at the start and end of a line are not saved, and neither are
//      line breaks at the end of a block. Several spaces count as the one
//      they show as; in a caption a no-break space is a space, too.
//   3. How something is spelled: the kind of a line break, tight or loose
//      lists and the labels of their items, formatting that covers only
//      spaces, a link that says its own address, which is a link anyway, and
//      whether `<b>` was typed or read: it is the same text.
//   4. A task without text is saved as an empty item: `- [ ]` is no task.
//   5. Code with `\|` in a table cell is saved as plain text: in a cell,
//      Markdown reads `\|` as `|`, in code as well. So is code with a
//      backtick in a link, where the reading view would not find its end.

const HOLDS_ONE = new Set(['table_cell', 'table_header']);

function inline(nodes, space, inCell) {
  // A run for each stretch of the same formatting.
  let runs = [];
  const isOwn = (m, text) => m.type === 'link' && !m.attrs.title && [text, `mailto:${text}`, `http://${text}`].includes(m.attrs.href);
  const isPlain = (m, { text, marks }) =>
    m.type === 'raw_html' || (m.type === 'inlineCode' && ((inCell && text.includes('\\|')) || (text.includes('`') && marks.some((o) => o.type === 'link'))));
  for (const node of nodes) {
    if (node.type === 'hardbreak') {
      runs.push({ break: true });
      continue;
    }
    const marksOf = (text) => (node.marks ?? []).filter((m) => !isPlain(m, node) && !isOwn(m, node.text) && !isOwn(m, text)).map((m) => JSON.stringify([m.type, m.attrs?.href, m.attrs?.title || null])).sort();
    const marks = marksOf(node.text);
    if (node.type !== 'text') runs.push({ node: JSON.stringify([node.type, node.attrs]), marks });
    else for (const text of node.text.split(space)) if (text) runs.push(!text.replace(space, '') && !marks.some((m) => m.startsWith('["inlineCode')) ? { space: true } : { text, marks: marksOf(text) });
  }
  // Two spaces show as one.
  runs = runs.filter((r, i) => !(r.space && runs[i - 1]?.space));
  const edge = (r) => !r || r.break;
  runs = runs.filter((r, i) => !(r.space && (edge(runs[i - 1]) || edge(runs[i + 1]))));
  while (runs.at(-1)?.break) runs.pop();
  const out = [];
  for (const run of runs) {
    const last = out.at(-1);
    if (run.text && last?.text && String(last.marks) === String(run.marks)) last.text += run.text;
    else out.push({ ...run });
  }
  return out;
}

/** A document (or node) without what does not count. */
export function accepted(node) {
  return simplify(node.toJSON());
}
function simplify({ type, attrs = {}, content = [] }, inCell = false) {
  if (['paragraph', 'heading', 'layout_figure'].includes(type)) return [type, attrs.level, attrs.src, attrs.alt, attrs.title, attrs.align, attrs.width, inline(content, type === 'layout_figure' ? /([ \t\n\u00a0]+)/ : /([ \t\n]+)/, inCell)];
  if (type === 'code_block') return [type, attrs.language, content.map((n) => n.text).join('')];
  let children = content.map((node) => simplify(node, HOLDS_ONE.has(type)));
  if (!HOLDS_ONE.has(type)) children = children.filter((c) => c[0] !== 'paragraph' || c.at(-1).length);
  const kept = { ...attrs };
  if (type === 'list_item' && !(content[0].content?.length && simplify(content[0]).at(-1).length)) kept.checked = null;
  if (type === 'list_item') delete kept.label;
  for (const name of ['delimiter', 'spread', 'marker', 'listType', 'colwidth', 'id']) delete kept[name];
  return [type, kept, children];
}
