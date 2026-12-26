// SPDX-License-Identifier: MPL-2.0

// How the editor reads and writes Markdown: the same dialect as the reading
// view (lib/markdown.js), and as little rewriting as possible.
//   - GFM tables, strikethrough and tasks; no footnotes, which the reading
//     view does not have either.
//   - A bare URL or address stays the text it is. (remark-gfm makes a link of
//     it and writes `<ada@example.com>`, or `ada\@example.com` for new text,
//     which the server would no longer recognise as an address.)
//   - `\@name` keeps its backslash: without it the person would be notified.
//   - Raw HTML is literal text.
//   - Layout blocks (lib/layoutBlocks.js).
import { $remark } from '@milkdown/utils';
import { gfmStrikethroughFromMarkdown, gfmStrikethroughToMarkdown } from 'mdast-util-gfm-strikethrough';
import { gfmTableFromMarkdown, gfmTableToMarkdown } from 'mdast-util-gfm-table';
import { gfmTaskListItemFromMarkdown, gfmTaskListItemToMarkdown } from 'mdast-util-gfm-task-list-item';
import { gfmStrikethrough } from 'micromark-extension-gfm-strikethrough';
import { gfmTable } from 'micromark-extension-gfm-table';
import { gfmTaskListItem } from 'micromark-extension-gfm-task-list-item';
import { defaultHandlers } from 'mdast-util-to-markdown';
import { visit } from 'unist-util-visit';
import { bareLinks, isBareLink, trimBack } from '../lib/bareLinks.js';
import { mapDenseDelimiters } from '../lib/denseText.js';
import { looksLikeBlock, parseAroundBlocks, writeBlock } from '../lib/layoutBlocks.js';
import { stripBidi } from '../lib/text.js';
import { literalUrl, literalUrlFromMarkdown } from './literalUrl.js';

const isWord = (char) => /[\p{L}\p{N}_]/u.test(char ?? '');
/** Whether what starts at `at` comes after a letter: then it is no address to the parser. `before`: what is before `text`. */
const isAfterLetter = (text, at, before) => (/^h/i.test(text.slice(at, at + 1)) ? /[a-z]$/i : /[\p{L}\p{N}]$/u).test(at ? text.slice(Math.max(0, at - 2), at) : before);

/** Whether a text ends in an address that whatever is written next would become part of. */
function endsInAddress(text) {
  let start = text.length;
  while (start > 0 && !/\s/.test(text[start - 1])) start--;
  let end = 0;
  for (const link of bareLinks(text.slice(start))) end = link.end;
  return end > 0 && start + end === text.length;
}

/** A text with its addresses spelled so that they are only text. */
const hideStart = (text) => text.replace(/:\/\/$/, '&#58;//').replace(/\.$/, '&#46;');
const hideAddresses = (text) => text.replace(/(https?):(?=\/\/)/gi, '$1&#58;').replace(/(www)\./gi, '$1&#46;');
/** The same for the start of one before a `<`: it would go on with the `\` there. */
const hideStarts = (text) => text.replace(/(https?):(?=\/\/\\<)/gi, '$1&#58;').replace(/(www)\.(?=\\<)/gi, '$1&#46;');
/** What would not be itself in the text of a link, where addresses are read as any text. */
const isMarkup = (text) => /[<[\]\\*~`]|(?<![\p{L}\p{N}])_|_(?![\p{L}\p{N}])/u.test(text);

/**
 * `out`, the text of `node` as written, with the address at its end in `<…>`
 * if what follows (`joinedTo`, see `note`) would become part of it.
 */
function closeAddress(out, node, state, before, hidden) {
  // The start of an address, which goes on after it.
  if (node.goesOn && /(?:https?:\/\/|www\.)$/i.test(node.value)) return hideStart(out);
  if (hidden || !node.joinedTo || !endsInAddress(node.value)) return out;
  const { start } = [...bareLinks(node.value)].at(-1);
  const address = node.value.slice(start);
  if (isAfterLetter(node.value, start, before)) return out;
  // A mail address ends by itself.
  if (!/^(?:https?:|www\.)/i.test(address)) return out;
  const written = writeAddress(address, state);
  // A `\` before it would be that of the `<`.
  const until = out.slice(0, out.length - written.length).replace(/(?<!\\)(?:\\\\)*\\$/, '$&\\');
  // A bracket that nothing closes would take in what follows.
  const target = written.split('(').length === written.split(')').length ? written : written.replace(/[()]/g, '\\$&');
  return until + (/^www\./i.test(address) ? `[${written}](http://${target})` : `<${written}>`);
}

/** An address as it is, but for a `|` that would end its table cell. */
const writeAddress = (text, state) => (state.stack.includes('tableCell') ? text.replaceAll('|', '\\|') : text);

/** The nodes beside `node`. */
function beside(node, parent) {
  const i = parent?.children.indexOf(node) ?? -1;
  return i < 0 ? {} : { previous: parent.children[i - 1], next: parent.children[i + 1], afterNext: parent.children[i + 2] };
}

/** What `node` leaves at its end for the next to join: its text, however deep. */
function lastText(node) {
  while (node?.children) node = node.children.at(-1);
  return node?.type === 'text' ? node.value : '';
}

/**
 * A link whose text is its address, as people type it. Never `<…>` for an
 * email address: the server finds those in plain text.
 */
function writeLink(node, parent, state, info) {
  const text = node.children.length === 1 && node.children[0].type === 'text' ? node.children[0].value : '';
  if (!node.title && isBareLink(text) && [text, `mailto:${text}`].includes(node.url)) {
    const { previous, next, afterNext } = beside(node, parent);
    const joins = endsInAddress(lastText(previous));
    // All that follows up to the next space must be punctuation, which is no part of the address.
    const after = next?.type === 'text' ? next.value : next && next.type !== 'break' ? (next.type === 'image' ? 'x' : info.after || 'x') : '';
    const ends = /^[.,;:!?)]*(\s|$)/.exec(after);
    const alone = !/[\p{L}\p{N}_/@.-]$/u.test(info.before) && ends && (ends[1] || !afterNext || afterNext.type === 'break' || !after);
    if (alone && !joins && !(node.joinedTo && !next)) return writeAddress(text, state);
    // Only `<` ends the address before it.
    if (joins && text === node.url && !text.includes('@')) return `<${writeAddress(text, state)}>`;
  }
  const { resourceLink } = state.options;
  state.options.resourceLink = true;
  try {
    return defaultHandlers.link(node, parent, state, info);
  } finally {
    state.options.resourceLink = resourceLink;
  }
}
writeLink.peek = () => '[';

/** A hard line break as its author wrote it, but no `\` where an address would take it. */
function writeBreak(node, parent, state, info) {
  const written = defaultHandlers.break(node, parent, state, info);
  const spaces = !node.backslash || endsInAddress(lastText(beside(node, parent).previous));
  return written === '\\\n' && spaces ? '  \n' : written;
}

/** An item as `defaultHandlers.listItem` wrote it, `written`, where its first line would say something else. */
function keepItem(node, written) {
  const [first] = node.children;
  // `* ***` would be a rule and no list, and layout blocks do not see that `- ```` starts code.
  if (first?.type === 'html') return written.replace(/^(\* +)\*{3}/, '$1---');
  // As would three bullets with nothing after them.
  if (first?.type === 'list') return written.replace(/^([-*]) (?=\1 \1[ \t]*(?:\n|$))/, '$1\n  ');
  return first?.type === 'code' ? written.replace(/^\S+ +/, (marker) => `${marker.trimEnd()}\n${' '.repeat(marker.length)}`) : written;
}

/** Whether the first line of a list or quote has bullets only. (Code starts on the next, see `keepItem`.) */
function startsEmpty({ type, children }) {
  if (['list', 'listItem', 'blockquote'].includes(type)) return !children.length || startsEmpty(children[0]);
  return type === 'code';
}

const endsInTable = (node) => node?.type === 'table' || (['list', 'listItem', 'blockquote'].includes(node?.type) && endsInTable(node.children.at(-1)));
/** Whether the first row of a table is like the line below it: `| - |`. */
const looksUnderlined = ({ children: [row] }) => row.children.every(({ children: [cell, more] }) => !more && /^\s*:?-+:?\s*$/.test(cell?.value ?? ''));

/**
 * What needs a blank line before it: after a paragraph a list that starts with
 * an empty item or not with 1, a table that would make a header of its last
 * line, and anything after HTML; a table after a list or quote, whose last
 * text would take it in; and a text after a table, which would be a row.
 */
function blankLineBefore(left, right) {
  if (right.type === 'paragraph' && endsInTable(left)) return 1;
  if (['list', 'blockquote'].includes(left.type) && right.type === 'table') return 1;
  if (left.type !== 'paragraph') return undefined;
  if (right.type === 'table' && looksUnderlined(right)) return 1;
  const late = ['list', 'blockquote'].includes(right.type) && (startsEmpty(right) || (right.ordered && (right.start ?? 1) !== 1));
  return late || left.children[0]?.type === 'html' || /^</.test(left.children[0]?.value) ? 1 : undefined;
}

/**
 * Change a tree from the editor to what Markdown can say. The editor has empty
 * paragraphs: places to type, and one before a list or other block that starts
 * an item. Written out, one could end the item or part a list. And `- [ ]`
 * without a text is no task but says `[ ]`.
 */
function prepareTree(node) {
  if (['paragraph', 'heading', 'layoutFigure', 'tableCell'].includes(node.type)) return void prepare(node);
  if (!node.children) return;
  node.children.forEach(prepareTree);
  if (!['listItem', 'blockquote', 'layoutColumn'].includes(node.type)) return;
  const isEmpty = (n) => n?.type === 'paragraph' && !n.children.length;
  if (node.type === 'listItem' && isEmpty(node.children[0])) node.checked = null;
  // No task starts with a space, of whatever kind.
  if (typeof node.checked === 'boolean' && node.children[0].type === 'paragraph') keepSpace(node.children[0].children, 0);
  node.children = node.children.filter((n) => !isEmpty(n));
  // The serializer would change the bullets of a list that has a rule in it.
  if (node.type === 'listItem' && node.children[0]?.type === 'thematicBreak') node.children[0] = { type: 'html', value: '***' };
}

const BLANK = /^[ \t\n]*$/;
const INLINE_TAG = /^<\/?(?:a|abbr|b|bdi|bdo|br|cite|code|del|dfn|em|i|img|ins|kbd|mark|q|s|samp|small|span|strong|sub|sup|time|u|var)\b/i;

/** A character as a reference, which means only itself. */
const spelled = (char) => ({ type: 'written', value: char === '\u00a0' ? '&nbsp;' : `&#x${char.codePointAt(0).toString(16)};` });

/** Write a space at the start of the text at `i`, such as a no-break space, so that it is not taken for one that means nothing. */
function keepSpace(nodes, i) {
  const node = nodes[i];
  if (node?.type !== 'text' || !/^\s/.test(node.value)) return;
  nodes.splice(i, 1, spelled(node.value[0]), ...(node.value.length > 1 ? [{ ...node, value: node.value.slice(1) }] : []));
}

/** A line end, too, breaks the line. */
const isBreak = (n) => n?.type === 'break' || (n?.type === 'text' && /^[ \t]*\n[ \t]*$/.test(n.value));

/** One text for those side by side, such as what is left of a tag: an address goes on through all of them. */
function joinTexts(nodes) {
  const isPlain = (n) => n?.type === 'text' && !n.value.includes('\n');
  return nodes.reduce((all, node) => {
    if (isPlain(node) && isPlain(all.at(-1))) all.push({ ...node, value: all.pop().value + node.value });
    else all.push(node);
    return all;
  }, []);
}

/** Take the line breaks at the edges of links and other marked text out of them: a link that ends in one swallows the next. */
function freeBreaks(nodes) {
  return joinTexts(nodes).flatMap((node) => {
    if (!node.children) return [node];
    node.children = freeBreaks(node.children);
    const first = node.children.findIndex((n) => !isBreak(n));
    if (first < 0) return node.children;
    const last = node.children.findLastIndex((n) => !isBreak(n));
    const after = node.children.splice(last + 1);
    return [...node.children.splice(0, first), node, ...after];
  });
}

/**
 * Make a block of text ready to be written: without what nobody sees at its
 * ends (spaces, and line breaks at its end), and with a note on each text that
 * something other than a space or a line end comes right after.
 */
function prepare(block) {
  // Milkdown gives an empty paragraph no `children`, which the task handler reads.
  const children = (block.children = spellEdges(freeBreaks(block.children ?? [])));
  const blank = (n) => n?.type === 'text' && BLANK.test(n.value);
  while (children.at(-1)?.type === 'break' || blank(children.at(-1))) children.pop();
  while (blank(children[0])) children.shift();
  const [first, last] = [children[0], children.at(-1)];
  if (last?.type === 'text') last.value = last.value.slice(0, trimBack(last.value, last.value.length, ' \t\n'));
  if (first?.type === 'text') first.value = first.value.replace(/^[ \t]+/, '');
  // A last line of nothing but such spaces would be no line.
  if (isBreak(children.at(-2)) && last?.type === 'text' && !last.value.trim()) keepSpace(children, children.length - 1);
  // Raw HTML that has come to start a block would make HTML of all of it.
  if (first?.type === 'html' && children[1] && /^<\/?[a-z][^<>]*>$/i.test(first.value) && (isBreak(children[1]) || !INLINE_TAG.test(first.value))) first.type = 'text';
  note(children, null, false, false);
}

const firstText = (node) => (node?.children ? firstText(node.children[0]) : node?.type === 'text' ? node.value : '');
const EMPHASIS = ['strong', 'emphasis'];
/** Whether what stands between these two starts or ends within a word. */
const isPartOfWord = (previous, next) => isWord(lastText(previous).at(-1)) || isWord(firstText(next)[0]);
/** Whether there is bold or italic in `nodes` that starts or ends within a word. */
const hasPartOfWord = (nodes) =>
  nodes.some((n, i) => (EMPHASIS.includes(n.type) && isPartOfWord(nodes[i - 1], nodes[i + 1])) || (n.children && hasPartOfWord(n.children)));

/**
 * `*a **b**c*d`: the reading view cannot tell which `*` ends what, and with a
 * letter on both sides `_` is no way out. A letter written as a reference is
 * one on neither side.
 */
function spellEdges(nodes) {
  const beside = new Set();
  nodes.forEach((node, i) => {
    if (!node.children) return;
    const isUnclear = EMPHASIS.includes(node.type) && isPartOfWord(nodes[i - 1], nodes[i + 1]) && hasPartOfWord(node.children);
    node.children = spellEdges(isUnclear ? spellBeside(node.children, new Set(node.children.filter((n) => EMPHASIS.includes(n.type)))) : node.children);
    if (isUnclear) beside.add(node);
  });
  return beside.size ? spellBeside(nodes, beside) : nodes;
}
/** `nodes` with the letters right before and after each of `marked` as references. @param {any[]} nodes @param {Set<any>} marked */
function spellBeside(nodes, marked) {
  return nodes.flatMap((node, i) => {
    // Part of an address has to stay what it is.
    if (node.type !== 'text' || [...bareLinks(node.value)].length) return [node];
    const chars = [...node.value];
    const first = marked.has(nodes[i - 1]) && isWord(chars[0]) ? [spelled(chars.shift())] : [];
    const last = marked.has(nodes[i + 1]) && isWord(chars.at(-1)) ? [spelled(chars.pop())] : [];
    return [...first, ...(chars.length ? [{ ...node, value: chars.join('') }] : []), ...last];
  });
}

/** Note on all in `nodes` whether what comes `after` them, or after it, would join an address at its end, and what is in a link. */
function note(nodes, after, outside, inLink) {
  nodes.forEach((node, i) => {
    const next = nodes[i + 1] ?? after;
    node.goesOn = !!next && next.type !== 'break';
    node.joinedTo = joins(next, outside && i === nodes.length - 1);
    node.inLink = inLink;
    if (!node.children) return;
    // The reading view would end `*a **b**c*` too early, but not `_a **b**c_`.
    if (EMPHASIS.includes(node.type) && hasPartOfWord(node.children) && !isPartOfWord(nodes[i - 1], next)) node.marker = '_';
    if (node.type === 'link') note(node.children, null, false, true);
    else note(node.children, next, true, inLink);
  });
}
function joins(next, outside) {
  if (!next || next.type === 'break' || next.type === 'html') return false;
  // Beside a text, only something of its own kind that knows of the address before it.
  if (next.type === 'text') return outside && !/^[\s<]/.test(next.value);
  // This is written as `<…>`, which ends the address before it.
  return outside || !(next.type === 'link' && !next.title && next.children[0]?.value === next.url && isBareLink(next.url));
}

/** Spaces at the edges of a line mean nothing in Markdown; the serializer would keep them as `&#x20;`. */
function trimEdges(text) {
  if (!text.includes('&#x')) return text;
  return text
    .split('\n')
    .map((line) => {
      const tail = /(?<!\\)&#x(?:20|9);$/.exec(line);
      return (tail ? line.slice(0, trimBack(line, tail.index, ' \t')) : line).replace(/^&#x(?:20|9);[ \t]*/, '');
    })
    .join('\n');
}

const FLOW = new Set(['root', 'blockquote', 'listItem', 'layoutColumn']);

// ---- reading -----------------------------------------------------------

const escapesFromMarkdown = {
  enter: {
    hardBreakEscape(token) {
      this.enter({ type: 'break', backslash: true }, token);
    },
  },
  exit: {
    characterEscapeValue(token) {
      const value = this.sliceSerialize(token);
      const text = this.stack.pop();
      const end = { line: token.end.line, column: token.end.column, offset: token.end.offset };
      if (value !== '@') {
        text.value += value;
        text.position.end = end;
        return;
      }
      // End the text before the backslash; the `@` is a node of its own.
      const siblings = this.stack[this.stack.length - 1].children;
      const start = { ...end, column: end.column - 2, offset: end.offset - 2 };
      if (text.value) text.position.end = start;
      else siblings.pop();
      siblings.push({ type: 'escapedAt', value: '@', position: { start, end } });
    },
  },
};

/** Put HTML that stands between blocks in a paragraph: it is text here. */
function wrapHtml(tree) {
  visit(tree, 'html', (node, index, parent) => {
    if (parent && FLOW.has(parent.type)) parent.children[index] = { type: 'paragraph', children: [node], position: node.position };
  });
}

/** Everything inside a layout block counts as being where the block is. */
function placeAt(node, position) {
  visit(node, (n) => {
    n.position = position;
  });
  return node;
}

/**
 * Parse with the delimiters of absurdly dense paragraphs taken for ordinary
 * characters, as the reading view does. Stand-ins of the same length keep every
 * offset true.
 */
function parseDense(parse) {
  return (text, file) => {
    const standIn = new Map();
    let next = 0xe100;
    const masked = mapDenseDelimiters(text, (c) => {
      while (!standIn.has(c)) {
        const free = String.fromCharCode(next++);
        if (!text.includes(free)) standIn.set(c, free);
      }
      return standIn.get(c);
    });
    const tree = parse(masked, file);
    if (!standIn.size) return tree;
    const real = new Map([...standIn].map(([c, free]) => [free, c]));
    const stands = new RegExp(`[${[...real.keys()].join('')}]`, 'g');
    visit(tree, (node) => {
      for (const key of ['value', 'url', 'alt', 'title', 'label', 'identifier', 'lang', 'meta']) {
        if (typeof node[key] === 'string') node[key] = node[key].replace(stands, (free) => real.get(free));
      }
    });
    return tree;
  };
}

/** Each row as wide as the widest, as the editor needs them: text in a cell too many is not lost. */
function squareTables(tree) {
  visit(tree, 'table', (table) => {
    const width = Math.max(...table.children.map((row) => row.children.length));
    for (const row of table.children) while (row.children.length < width) row.children.push({ type: 'tableCell', children: [] });
    if (table.align) while (table.align.length < width) table.align.push(null);
  });
}

/** `[label]` in a text, as definitions are found by it. */
const labelOf = (label) => label.trim().replace(/\s+/g, ' ').toLowerCase().toUpperCase();

/** Without the characters that turn text around, also those written as references, as the reading view has it. */
function withoutBidi(tree) {
  visit(tree, (node) => {
    for (const part of [node, node.image]) for (const key of ['value', 'alt', 'title', 'label']) if (part?.[key] && node.type !== 'definition') part[key] = stripBidi(part[key]);
  });
  // The editor has no empty texts.
  visit(tree, (node) => {
    if (node.children) node.children = node.children.filter((n) => n.type !== 'text' || n.value);
  });
}

/** A parser that knows layout blocks, around `parse` (remark's own). */
function layoutParser(parse) {
  const read = (source, file, columns) => {
    const { parsed, blocks } = parseAroundBlocks(
      source,
      (text) => {
        const tree = parse(text, file);
        const breaks = new Map();
        tree.children.forEach((node, i) => node.type === 'thematicBreak' && breaks.set(node.position.start.offset, i));
        return { tree, breaks };
      },
      { columns },
    );
    const { tree, breaks } = parsed;
    // What each definition says, for keepDefinitions; its position may not last.
    visit(tree, 'definition', (n) => {
      n.markdown ??= source.slice(n.position.start.offset, n.position.end.offset);
    });
    if (blocks.length) {
      const definitions = new Map();
      for (const n of tree.children) if (n.type === 'definition' && !definitions.has(labelOf(n.label))) definitions.set(labelOf(n.label), n.markdown);
      const inner = (text) => {
        // Lend it the definitions it may use, and no more: there can be thousands.
        const lent = new Set();
        for (const [, label] of text.matchAll(/\[((?:\\[^]|[^\\[\]])+)\]/g)) lent.add(definitions.get(labelOf(label)));
        lent.delete(undefined);
        const root = read([text, '', ...lent].join('\n'), file, false);
        // Only the text itself, not the definitions lent to it.
        return root.children.filter((n) => n.position.start.offset < text.length);
      };
      for (const block of blocks) {
        const i = breaks.get(block.at);
        const { position } = tree.children[i];
        const start = position.start;
        const line = start.line + block.to - block.from - 1;
        const at = { start, end: { line, column: 1 + block.end - (source.lastIndexOf('\n', block.end - 1) + 1), offset: block.end } };
        tree.children[i] = placeAt(blockNode(block, inner), at);
      }
    }
    return tree;
  };
  return (source, file) => {
    const tree = read(source, file, true);
    if (source.includes('&#') || stripBidi(source) !== source) withoutBidi(tree);
    squareTables(tree);
    wrapHtml(tree);
    return tree;
  };
}

/** Parse a caption: `- ` or `1. ` at the start of a line is text there, as in the reading view. */
function inlineOnly(text, inner) {
  // A space that Markdown does not skip: no block starts after it.
  const guard = '\u205f';
  if (text.includes(guard)) return inner(text);
  const nodes = inner(text.replace(/^/gm, guard));
  for (const paragraph of nodes) {
    visit(paragraph, (node) => {
      for (const key of ['value', 'alt', 'title', 'url']) if (typeof node[key] === 'string') node[key] = node[key].replaceAll(guard, '');
    });
    if (paragraph.children) paragraph.children = paragraph.children.filter((n) => n.type !== 'text' || n.value);
  }
  return nodes;
}

function blockNode(block, inner) {
  switch (block.kind) {
    case 'figure': {
      const image = inner(block.image)[0].children[0];
      const paragraphs = block.caption ? inlineOnly(block.caption, inner) : [];
      const phrasing = paragraphs.length === 1 && paragraphs[0].type === 'paragraph';
      const children = phrasing ? paragraphs[0].children : block.caption ? [{ type: 'text', value: block.caption }] : [];
      return { type: 'layoutFigure', attrs: block.attrs, image: { src: image.url, alt: image.alt ?? '', title: image.title ?? '' }, children };
    }
    case 'file':
      return { type: 'layoutFile', attrs: block.attrs, label: block.label };
    case 'table':
      return { type: 'layoutTable', attrs: block.attrs, children: inner(block.table) };
    default:
      return { type: 'layoutColumns', children: block.columns.map((c) => ({ type: 'layoutColumn', children: inner(c) })) };
  }
}

// ---- writing -----------------------------------------------------------

const SPANS = ['autolink', 'destinationLiteral', 'destinationRaw', 'reference', 'titleQuote', 'titleApostrophe'];
const inText = (pattern) => ({ inConstruct: 'phrasing', notInConstruct: SPANS, ...pattern });

// Characters that mean nothing where they stand are not escaped: `2 * 3`,
// `~/.config`, `[WIP]`, `R&D`. These replace remark's broader patterns.
const TUNED = [
  // (`_compiled` is what the serializer makes of `before` and `after`. With
  // those it would leave out one of two in a row, but `\**` can still end bold.)
  ...['*', '_'].map((c) => inText({ character: c, _compiled: new RegExp(`(?<=\\S)\\${c}|\\${c}(?=\\S)`, 'g') })),
  // A `~` can only end a strikethrough after something that is not a space, and
  // beside one it would make a longer fence.
  inText({ character: '~', _compiled: /(?<=\S)~|~(?=~)/g }),
  { atBreak: true, character: '~', after: '~~' },
  { atBreak: true, character: '[', after: '(?:[ \\txX]\\]|[^\\]]+\\]:)' },
  { character: '&', after: '(?:#\\d{1,7}|#[xX][\\da-fA-F]{1,6}|[A-Za-z][A-Za-z\\d]{1,31});', inConstruct: ['phrasing', 'titleQuote', 'destinationLiteral', 'destinationRaw'] },
];
const ANY_BRACKET = inText({ character: '[' });
const broad = (p) =>
  ('*_~['.includes(p.character) && p.inConstruct === 'phrasing') || (p.atBreak && '~['.includes(p.character)) || (p.character === '&' && p.inConstruct?.includes('phrasing'));

/** To the reading view, a line like the one below a table's header makes a table of the line before it, or ends a heading. */
const escapeDelimiters = (text) => text.replace(/^( {0,3})\|(?=[-:| \t]*$)/gm, '$1\\|');

/** Escape a line that would start (or, `inside` one, end) a layout block. */
const escapeFences = (text, inside) =>
  text
    .split('\n')
    .map((line) => (looksLikeBlock(line, inside) ? line.replace(':', '\\:') : line))
    .join('\n');

const taskItems = gfmTaskListItemToMarkdown();
const tables = gfmTableToMarkdown({ tablePipeAlign: false });

function toMarkdownExtension(reader) {
  const tuned = new WeakSet();
  let depth = 0;
  const inside = (fn) => {
    depth++;
    try {
      return fn();
    } finally {
      depth--;
    }
  };
  const tune = (state) => {
    if (tuned.has(state)) return;
    tuned.add(state);
    const kept = state.unsafe.filter((p) => !broad(p));
    // With link definitions around, any `[word]` can be a link.
    state.unsafe = [...kept, ...TUNED, ...(reader.definitions ? [ANY_BRACKET] : [])];
  };
  return {
    extensions: [
      {
        ...taskItems,
        join: [blankLineBefore],
        handlers: {
          paragraph: (node, parent, state, info) =>
            escapeDelimiters(escapeFences(trimEdges(taskItems.handlers.paragraph(node, parent, state, info)), depth > 0)),
          heading: (node, parent, state, info) => escapeDelimiters(escapeFences(trimEdges(defaultHandlers.heading(node, parent, state, info)), depth > 0)),
          link: writeLink,
          break: writeBreak,
          listItem: (node, parent, state, info) => keepItem(node, defaultHandlers.listItem(node, parent, state, info)),
          written: (node) => node.value,
          // Code cannot say `\|` in a table, nor a backtick in a link for the reading view, but text can.
          inlineCode: (node, parent, state, info) =>
            (state.stack.includes('tableCell') && node.value.includes('\\|')) || (node.inLink && node.value.includes('`')) ? state.handle({ type: 'text', value: node.value }, parent, state, info) : tables.handlers.inlineCode(node, parent, state, info),
          escapedAt: (node) => node.value.replaceAll('@', '\\@'),
          layoutFigure: (node, _, state, info) =>
            inside(() => {
              // Its alt text is escaped as in a paragraph.
              const leave = state.enter('phrasing');
              const image = state.handle({ type: 'image', url: node.image.src, alt: node.image.alt, title: node.image.title || null }, node, state, { ...info, before: '\n', after: '\n' });
              leave();
              const exit = state.enter('phrasing');
              const caption = trimEdges(state.containerPhrasing(node, { ...info, before: '\n', after: '\n' }))
                .trim()
                // Any `::` at the start of a line would end the figure.
                .replace(/^( {0,3}):(?=:)/gm, '$1\\:');
              exit();
              return writeBlock({ kind: 'figure', attrs: node.attrs, image, caption });
            }),
          layoutFile: (node) => writeBlock({ kind: 'file', attrs: node.attrs, label: node.label }),
          layoutTable: (node, _, state, info) => writeBlock({ kind: 'table', attrs: node.attrs, table: state.handle(node.children[0], node, state, info) }),
          layoutColumns: (node, _, state, info) =>
            inside(() => writeBlock({ kind: 'columns', columns: node.children.map((c) => state.containerFlow(c, info).replace(/^\n+|\n+$/g, '')) })),
        },
      },
    ],
    /** Milkdown's text handler, leaving bare URLs and addresses alone. */
    text: (writeText) => function text(node, parent, state, info) {
      const write = (...args) => hideStarts(writeText(...args));
      tune(state);
      const value = node.value ?? '';
      // Only what was raw HTML has line ends in it.
      const lines = value.split(/\n+/);
      if (lines.length > 1) {
        const edges = (i) => ({ before: i ? '\n' : info.before, after: i < lines.length - 1 ? '\n' : info.after });
        return lines.map((line, i) => text({ ...node, value: line }, parent, state, { ...info, ...edges(i) })).join('\n');
      }
      // Addresses mean nothing in a link, but would run on into what follows.
      if (node.inLink && (node.joinedTo || isMarkup(value)) && /https?:\/\/|www\./i.test(value)) return hideAddresses(write(node, parent, state, info));
      let out = '';
      let at = 0;
      let hidden = false;
      const between = (from, to) => ({ ...info, before: from ? value[from - 1] : info.before, after: to < value.length ? value[to] : info.after });
      const piece = (from, to) => {
        if (from === to) return;
        // An address ends at a `<`, but would take a `\` before it.
        if (from && value[from] === '<') {
          out += '<';
          if (++from === to) return;
        }
        out += write({ ...node, value: value.slice(from, to) }, parent, state, between(from, to));
      };
      for (const { start, end } of bareLinks(value)) {
        if (isAfterLetter(value, start, info.before)) continue;
        piece(at, start);
        const address = value.slice(start, end);
        hidden = (node.joinedTo && end === value.length && /[[\]`\\>]/.test(address)) || (address.includes('*') && EMPHASIS.some((type) => state.stack.includes(type)));
        out += hidden ? hideAddresses(write({ ...node, value: address }, parent, state, between(start, end))) : writeAddress(address, state);
        at = end;
      }
      piece(at, value.length);
      return at || out ? closeAddress(out, node, state, info.before, hidden) : write(node, parent, state, info);
    },
  };
}

const push = (data, key, ...items) => (data[key] ??= []).push(...items);

/** The remark plugin, and the text handler that belongs in remarkStringifyOptionsCtx. */
export function oxidocketMarkdown() {
  const reader = { definitions: false };
  const writer = toMarkdownExtension(reader);
  const plugin = $remark(
    'oxidocketMarkdown',
    () =>
      function () {
        const data = this.data();
        push(data, 'micromarkExtensions', literalUrl, gfmStrikethrough(), gfmTable(), gfmTaskListItem());
        push(data, 'fromMarkdownExtensions', gfmStrikethroughFromMarkdown(), gfmTableFromMarkdown(), gfmTaskListItemFromMarkdown(), literalUrlFromMarkdown, escapesFromMarkdown);
        push(data, 'toMarkdownExtensions', gfmStrikethroughToMarkdown(), tables, ...writer.extensions);
        const parse = layoutParser(parseDense(this.parser));
        this.parser = (source, file) => {
          reader.definitions ||= /^ {0,3}\[[^\]]+\]:/m.test(source);
          return parse(String(source), file);
        };
        const write = this.compiler;
        this.compiler = (tree, file) => {
          prepareTree(tree);
          return write(tree, file);
        };
      },
  );
  return { plugin, text: writer.text };
}
