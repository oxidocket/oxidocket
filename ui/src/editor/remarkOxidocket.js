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
import { gfmAutolinkLiteral } from 'micromark-extension-gfm-autolink-literal';
import { gfmStrikethrough } from 'micromark-extension-gfm-strikethrough';
import { gfmTable } from 'micromark-extension-gfm-table';
import { gfmTaskListItem } from 'micromark-extension-gfm-task-list-item';
import { defaultHandlers } from 'mdast-util-to-markdown';
import { visit } from 'unist-util-visit';
import { looksLikeBlock, parseAroundBlocks, writeBlock } from '../lib/layoutBlocks.js';

/** URLs and addresses as people type them: written as they are, never escaped. */
export const BARE_LINK = /(?:https?:\/\/|www\.)[^\s<]+|[\p{L}\p{N}\p{M}._%+-]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+/giu;

const WHOLE_LINK = new RegExp(`^(?:${BARE_LINK.source})$`, 'iu');

/**
 * A link whose text is its address, as people type it. Never `<…>`: the server
 * finds email addresses in plain text.
 */
function writeLink(node, parent, state, info) {
  const text = node.children.length === 1 && node.children[0].type === 'text' ? node.children[0].value : '';
  const alone = !/[\p{L}\p{N}_/@.-]$/u.test(info.before) && /^(?:$|[\s.,;:!?)])/.test(info.after);
  if (alone && !node.title && WHOLE_LINK.test(text) && [text, `mailto:${text}`].includes(node.url)) return text;
  const { resourceLink } = state.options;
  state.options.resourceLink = true;
  try {
    return defaultHandlers.link(node, parent, state, info);
  } finally {
    state.options.resourceLink = resourceLink;
  }
}
writeLink.peek = () => '[';

/** Spaces at the edges of a line mean nothing in Markdown; the serializer would keep them as `&#x20;`. */
const trimEdges = (text) => text.replace(/[ \t]*(?<!\\)&#x(?:20|9);$/gm, '').replace(/^&#x(?:20|9);[ \t]*/gm, '');

const FLOW = new Set(['root', 'blockquote', 'listItem']);

// ---- reading -----------------------------------------------------------

const literalsFromMarkdown = {
  enter: {
    literalAutolink(token) {
      this.enter({ type: 'text', value: this.sliceSerialize(token) }, token);
    },
  },
  exit: {
    literalAutolink(token) {
      this.exit(token);
    },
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
    if (blocks.length) {
      const definitions = tree.children.filter((n) => n.type === 'definition').map((n) => source.slice(n.position.start.offset, n.position.end.offset));
      const inner = (text) => {
        const root = read(`${text}\n\n${definitions.join('\n')}`, file, false);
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
    wrapHtml(tree);
    return tree;
  };
}

function blockNode(block, inner) {
  switch (block.kind) {
    case 'figure': {
      const image = inner(block.image)[0].children[0];
      const paragraphs = block.caption ? inner(block.caption) : [];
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
  inText({ character: '*', before: '\\S' }),
  inText({ character: '*', after: '\\S' }),
  inText({ character: '_', before: '\\S' }),
  inText({ character: '_', after: '\\S' }),
  // A `~` can only end a strikethrough after something that is not a space.
  inText({ character: '~', before: '\\S' }),
  { atBreak: true, character: '~', after: '~~' },
  { atBreak: true, character: '[', after: '(?:[ \\txX]\\]|[^\\]]+\\]:)' },
  { character: '&', after: '(?:#\\d{1,7}|#[xX][\\da-fA-F]{1,6}|[A-Za-z][A-Za-z\\d]{1,31});', inConstruct: ['phrasing', 'titleQuote', 'destinationLiteral', 'destinationRaw'] },
];
const ANY_BRACKET = inText({ character: '[' });
const broad = (p) =>
  ('*_~['.includes(p.character) && p.inConstruct === 'phrasing') || (p.atBreak && '~['.includes(p.character)) || (p.character === '&' && p.inConstruct?.includes('phrasing'));

/** Escape a line that would start (or, `inside` one, end) a layout block. */
const escapeFences = (text, inside) =>
  text
    .split('\n')
    .map((line) => (looksLikeBlock(line, inside) ? line.replace(':', '\\:') : line))
    .join('\n');

const taskItems = gfmTaskListItemToMarkdown();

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
        handlers: {
          paragraph: (node, parent, state, info) => escapeFences(trimEdges(taskItems.handlers.paragraph(node, parent, state, info)), depth > 0),
          heading: (node, parent, state, info) => trimEdges(defaultHandlers.heading(node, parent, state, info)),
          link: writeLink,
          escapedAt: (node) => node.value.replaceAll('@', '\\@'),
          layoutFigure: (node, _, state, info) =>
            inside(() => {
              const image = state.handle({ type: 'image', url: node.image.src, alt: node.image.alt, title: node.image.title || null }, node, state, { ...info, before: '\n', after: '\n' });
              const exit = state.enter('phrasing');
              const caption = escapeFences(state.containerPhrasing(node, { ...info, before: '\n', after: '\n' }).trim(), true);
              exit();
              return writeBlock({ kind: 'figure', attrs: node.attrs, image, caption });
            }),
          layoutFile: (node) => writeBlock({ kind: 'file', attrs: node.attrs, label: node.label }),
          layoutTable: (node, _, state, info) => writeBlock({ kind: 'table', attrs: node.attrs, table: state.handle(node.children[0], node, state, info) }),
          layoutColumns: (node, _, state, info) =>
            inside(() => writeBlock({ kind: 'columns', columns: node.children.map((c) => state.containerFlow(c, info).trim()) })),
        },
      },
    ],
    /** Milkdown's text handler, leaving bare URLs and addresses alone. */
    text: (write) => (node, parent, state, info) => {
      tune(state);
      const value = node.value ?? '';
      let out = '';
      let at = 0;
      const piece = (from, to) => {
        if (from === to) return;
        const before = from ? value[from - 1] : info.before;
        const after = to < value.length ? value[to] : info.after;
        out += write({ ...node, value: value.slice(from, to) }, parent, state, { ...info, before, after });
      };
      for (const m of value.matchAll(BARE_LINK)) {
        piece(at, m.index);
        out += m[0];
        at = m.index + m[0].length;
      }
      piece(at, value.length);
      return at || out ? out : write(node, parent, state, info);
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
        push(data, 'micromarkExtensions', gfmAutolinkLiteral(), gfmStrikethrough(), gfmTable(), gfmTaskListItem());
        push(data, 'fromMarkdownExtensions', gfmStrikethroughFromMarkdown(), gfmTableFromMarkdown(), gfmTaskListItemFromMarkdown(), literalsFromMarkdown);
        push(data, 'toMarkdownExtensions', gfmStrikethroughToMarkdown(), gfmTableToMarkdown({ tablePipeAlign: false }), ...writer.extensions);
        const parse = layoutParser(this.parser);
        this.parser = (source, file) => {
          reader.definitions ||= /^ {0,3}\[[^\]]+\]:/m.test(source);
          return parse(String(source), file);
        };
      },
  );
  return { plugin, text: writer.text };
}
