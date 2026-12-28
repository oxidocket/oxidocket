// SPDX-License-Identifier: MPL-2.0

// The reading view's HTML as a document of the editor, so that a test can
// compare what a reader gets with what was on the screen (randomEdits.test.js).
import { accepted } from './accepted.js';

const MARKS = { STRONG: 'strong', EM: 'emphasis', DEL: 'strike_through', CODE: 'inlineCode' };
const BLOCKS = { P: 'paragraph', UL: 'bullet_list', OL: 'ordered_list', LI: 'list_item', BLOCKQUOTE: 'blockquote', HR: 'hr', PRE: 'code_block', TABLE: 'table', FIGURE: 'layout_figure' };
/** `left` of the class `md-align-left`. */
const said = (dom, name) => [...dom.classList].find((c) => c.startsWith(`md-${name}-`))?.slice(name.length + 4);
const placed = (dom) => ({ align: said(dom, 'align'), width: Number(said(dom, 'w')) });

const HOLDERS = { 'md-columns': 'layout_columns', 'md-column': 'layout_column', 'md-table': 'layout_table', 'md-file': 'layout_file' };

/** An address as the browser would open it. */
const resolved = (address) => {
  try {
    return decodeURI(new URL(address, 'http://here/').href);
  } catch {
    return address;
  }
};

function inline(dom, marks = []) {
  return [...dom.childNodes].flatMap((n) => {
    if (n.nodeType === 3) return [{ type: 'text', text: n.data, marks }];
    if (n.tagName === 'BR') return [{ type: 'hardbreak' }];
    if (n.tagName === 'IMG') return [{ type: 'image', attrs: { src: n.getAttribute('src'), alt: n.alt, title: n.title }, marks }];
    if (n.tagName === 'A') return inline(n, [...marks, { type: 'link', attrs: { href: n.getAttribute('href'), title: n.title } }]);
    return inline(n, MARKS[n.tagName] ? [...marks, { type: MARKS[n.tagName] }] : marks);
  });
}

function blockOf(dom) {
  if (dom.classList?.contains('md-grid')) return blockOf(dom.firstElementChild);
  const type = BLOCKS[dom.tagName] ?? (/^H\d$/.test(dom.tagName) ? 'heading' : HOLDERS[dom.classList?.[0]]);
  if (!type) return null;
  if (type === 'paragraph') return { type, content: inline(dom) };
  if (type === 'heading') return { type, attrs: { level: Number(dom.tagName[1]) }, content: inline(dom) };
  if (type === 'code_block') return { type, content: [{ type: 'text', text: dom.textContent.replace(/\n$/, '') }] };
  if (type === 'layout_file') return { type, attrs: { ref: dom.querySelector('a').getAttribute('href').split('/').at(-2), label: dom.querySelector('.md-file-name').textContent, view: said(dom, 'view'), ...placed(dom) } };
  if (type === 'layout_figure') return { type, attrs: { src: dom.querySelector('img').getAttribute('src'), alt: dom.querySelector('img').alt, ...placed(dom) }, content: inline(dom.querySelector('figcaption') ?? document.createElement('p')) };
  if (type === 'table') {
    const cell = (c) => ({ type: c.tagName === 'TH' ? 'table_header' : 'table_cell', attrs: { alignment: c.getAttribute('align') }, content: [{ type: 'paragraph', content: inline(c) }] });
    return { type, content: [...dom.rows].map((row, y) => ({ type: y ? 'table_row' : 'table_header_row', content: [...row.cells].map(cell) })) };
  }
  const box = type === 'list_item' && dom.querySelector(':scope > input, :scope > p:first-child > input');
  return { type, attrs: { order: dom.start || 1, checked: box ? box.checked : null }, content: dom.childNodes.length || type !== 'list_item' ? blocksIn(dom) : [{ type: 'paragraph' }] };
}

/** What is in an element: its blocks, and text between them as paragraphs. */
function blocksIn(dom) {
  const blocks = [];
  let loose = null;
  for (const n of [...dom.childNodes]) {
    const block = n.nodeType === 1 ? blockOf(n) : null;
    if (block) {
      loose = null;
      blocks.push(block);
    } else {
      if (!loose) blocks.push((loose = { type: 'paragraph', content: [] }));
      loose.content.push(...inline({ childNodes: [n] }));
    }
  }
  return blocks;
}

// What a reader can see of each node. Not the language of a code block: the
// reading view does not say it, and what is saved of it is compared elsewhere.
const SEEN = { heading: ['level'], ordered_list: ['order'], list_item: ['checked'], table_header: ['alignment'], table_cell: ['alignment'], layout_file: ['ref', 'label', 'view', 'align', 'width'], layout_figure: ['src', 'alt', 'align', 'width'], image: ['src', 'alt', 'title'], link: ['href', 'title'] };
const ADDRESSES = new Set(['src', 'href']);
function seen({ type, attrs, content, marks, ...rest }) {
  if (type === 'heading' && content?.length) content = trimmed(content);
  const own = Object.fromEntries((SEEN[type] ?? []).map((name) => [name, ADDRESSES.has(name) && attrs[name] !== rest.text ? resolved(attrs[name]) : attrs[name] || null]));
  return { type, attrs: own, ...rest, ...(content && { content: content.map(seen) }), ...(marks && { marks: marks.filter((m) => m.type !== 'escaped_at').map((m) => (ownAddress(m, rest.text) ? { type: 'raw_html' } : seen(m))) }) };
}
/** The reading view shows no space of any kind at the edges of a heading. */
function trimmed(content) {
  const edge = (node, pattern) => (node.text ? { ...node, text: node.text.replace(pattern, '') } : node);
  return content.with(0, edge(content[0], /^\s+/)).map((node, i, all) => (i === all.length - 1 ? edge(node, /\s+$/) : node));
}
/** An address that says itself is a link in one view and a text in the other. */
const ownAddress = (mark, text) => mark.type === 'link' && !mark.attrs.title && [text, `mailto:${text}`, `http://${text}`].some((a) => resolved(a) === resolved(mark.attrs.href));

/** What a reader of a document sees: the same for the editor's `node` and the reading view's `html` of it. */
export const seenIn = (node) => accepted({ toJSON: () => seen(node.toJSON()) });
export function seenInHtml(html) {
  const dom = document.createElement('div');
  dom.innerHTML = html;
  return accepted({ toJSON: () => seen({ type: 'doc', content: blocksIn(dom) }) });
}
