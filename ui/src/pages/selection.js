// SPDX-License-Identifier: MPL-2.0

// What someone selected in the text of a page: as Markdown to quote, as one
// line, and where it ends. Chips count as what was written, not as the title
// and status they show (lib/referenceChips.js).
import { escapeText, linkTo } from '../lib/asMarkdown.js';
import { ADDED_TO_FILES } from '../lib/attachments.js';
import { asWritten } from '../lib/referenceChips.js';
import { pageInHref } from '../lib/references.js';

const BLOCKS = new Set(['ADDRESS', 'ASIDE', 'BLOCKQUOTE', 'DD', 'DIV', 'DL', 'DT', 'FIGCAPTION', 'FIGURE', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'HR', 'LI', 'OL', 'P', 'PRE', 'SECTION', 'TABLE', 'TBODY', 'THEAD', 'TR', 'UL']);
/** Not part of the text: icons, the kind, size and preview of a file, and what links a heading to itself. */
const isExtra = (el) => ['svg', 'BUTTON', 'SELECT', 'INPUT'].includes(el.nodeName) || el.matches(`a.anchor, ${ADDED_TO_FILES}`);
/** @template {ParentNode} T @param {T} copy @returns {T} */
export function withoutExtras(copy) {
  for (const el of copy.querySelectorAll('*')) if (isExtra(el)) el.remove();
  return copy;
}

/** Each paragraph, item or row in `fragment`, a copy of what is on the screen. @param {Node} fragment @returns {{ md: string, plain: string, item?: boolean, row?: boolean, code?: boolean }[]} */
export function linesOf(fragment) {
  const lines = [];
  /** @type {ReturnType<typeof linesOf>[number]} */
  let now = { md: '', plain: '' };
  const end = () => {
    if (now.plain.trim() || now.md.trim()) lines.push({ ...now, md: now.md.trim(), plain: now.plain.trim() });
    now = { md: '', plain: '' };
  };
  const add = (md, plain) => {
    now.md += md;
    now.plain += plain;
  };
  const read = (node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      const text = node.nodeValue.replace(/\s+/g, ' ');
      // A mark at the start of a line means more than one in the middle.
      return add(now.md.trim() ? escapeText(`.${text}`).slice(1) : escapeText(text.trimStart()), text);
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return node.childNodes.forEach(read);
    const text = node.textContent;
    if (node.nodeName === 'PRE') {
      end();
      const fence = '`'.repeat(Math.max(3, ...[...text.matchAll(/`+/g)].map((m) => m[0].length + 1)));
      lines.push({ md: `${fence}\n${text.replace(/\n$/, '')}\n${fence}`, plain: text.replace(/\n$/, ''), code: true });
      return;
    }
    if (node.nodeName === 'CODE' && !text.includes('`')) return add(`\`${text}\``, text);
    if (node.nodeName === 'IMG') return add(escapeText(node.alt), node.alt);
    if (node.nodeName === 'BR') return add(' ', '\n');
    // An address without words of its own.
    if (node.nodeName === 'A' && node.href === text.trim()) return add(node.href, node.href);
    if (node.nodeName === 'A' && text.trim()) return add(linkTo(text.trim(), pageInHref(node.getAttribute('href')) ? node.getAttribute('href') : node.href), text);
    const block = BLOCKS.has(node.nodeName);
    if (block) end();
    if (node.nodeName === 'LI') now.item = true;
    if (node.nodeName === 'TR') now.row = true;
    // The line ends between cells are nobody's text.
    [...(node.nodeName === 'TR' ? node.children : node.childNodes)].forEach(read);
    if (block) end();
    if (['TD', 'TH'].includes(node.nodeName)) add('  ', '\t');
  };
  read(withoutExtras(asWritten(fragment)));
  end();
  return lines;
}

/** @param {ReturnType<typeof linesOf>} lines */
export const markdownOf = (lines) => lines.map((l, i) => `${i ? (l.item && lines[i - 1].item ? '\n' : '\n\n') : ''}${l.item ? '- ' : ''}${l.md}`).join('');

/** For programs that know no formatting. @param {ReturnType<typeof linesOf>} lines */
export const plainOf = (lines) => lines.map((l, i) => `${i ? ((l.item && lines[i - 1].item) || (l.row && lines[i - 1].row) ? '\n' : '\n\n') : ''}${l.plain}`).join('');

const MOST = 120;
/** The first line, cut between words. @param {ReturnType<typeof linesOf>} lines */
export function summaryOf(lines) {
  const { plain = '', code } = lines[0] ?? {};
  const line = (code ? plain.trim().split('\n')[0] : plain).replace(/\s+/g, ' ');
  if (line.length <= MOST) return line;
  const cut = [...line.slice(0, MOST)].join('').replace(/[\uD800-\uDBFF]$/, '');
  return `${cut.slice(0, Math.max(cut.lastIndexOf(' '), MOST / 2)).trimEnd()}…`;
}

/**
 * The text in `root` as it was written, and how far into it `range` ends: after
 * the whole of a link or code that it ends in.
 * @param {Element} root @param {Range} range @returns {{ text: string, end: number }}
 */
export function endOf(root, range) {
  let text = '';
  let end = 0;
  const { endContainer } = range;
  const inside = (/** @type {Element} */ (endContainer.nodeType === Node.ELEMENT_NODE ? endContainer : endContainer.parentElement)).closest('a, code');
  const read = (node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      if (node === range.endContainer) end = text.length + range.endOffset;
      else if (range.comparePoint(node, node.length) <= 0) end = text.length + node.length;
      text += node.nodeValue;
      return;
    }
    if (isExtra(node)) return;
    const written = node.dataset.written ?? node.dataset.issue;
    if (written) {
      text += written;
      if (range.comparePoint(node, 0) <= 0) end = text.length;
      return;
    }
    const block = BLOCKS.has(node.nodeName) || ['TD', 'TH', 'BR'].includes(node.nodeName);
    if (block) text += '\n';
    node.childNodes.forEach(read);
    if (node === inside) end = text.length;
    if (block) text += '\n';
  };
  root.childNodes.forEach(read);
  return { text, end };
}
