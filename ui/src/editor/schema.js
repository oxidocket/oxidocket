// SPDX-License-Identifier: MPL-2.0

// What an editor document is made of: Milkdown's CommonMark and GFM nodes,
// with a few replaced, plus the layout blocks. Everything untrusted (link
// targets, image sources, pasted HTML) passes the rules of lib/markdown.js here.
import { codeBlockSchema, hardbreakSchema, headingAttr, headingSchema, htmlAttr, htmlSchema, imageSchema, linkSchema, schema as commonmarkSchema } from '@milkdown/preset-commonmark';
import { footnoteDefinitionSchema, footnoteReferenceSchema, schema as gfmSchema, tableCellSchema, tableHeaderSchema, tableSchema } from '@milkdown/preset-gfm';
import { Fragment } from '@milkdown/prose/model';
import { $markSchema, $node, $nodeSchema } from '@milkdown/utils';
import { layoutAttrs } from '../lib/layoutBlocks.js';
import { isSafeHref, safeHref } from '../lib/markdown.js';

/** A plugin list without some of its plugins. */
export const without = (list, ...gone) => {
  const drop = new Set(gone.flat());
  return list.filter((x) => !drop.has(x));
};

// A whole tag, or HTML from one up to a `>`. What may hold blank lines also takes the rest of its last line.
const ATTRIBUTE = `\\s+[a-z_:][\\w.:-]*(?:\\s*=\\s*(?:[^\\s"'=<>\`]+|'[^']*'|"[^"]*"))?`;
const TAG = `<(?:[a-z][a-z0-9-]*(?:${ATTRIBUTE})*\\s*/?|/[a-z][a-z0-9-]*\\s*|![a-z][^>]*)>`;
const RAW_HTML = new RegExp(`^(?:${TAG}(?:[^]*>)?\\s*|<!--[^]*?-->.*|<\\?[^]*?\\?>.*|<(script|pre|style|textarea)\\b[^]*?</\\1>.*)$`, 'i');

/** Raw HTML: shown as the text it is, written back as it is. */
export const rawHtml = $markSchema('raw_html', () => ({
  inclusive: false,
  excludes: '_',
  parseDOM: [{ tag: 'span[data-raw-html]' }],
  toDOM: () => ['span', { 'data-raw-html': '' }, 0],
  parseMarkdown: {
    match: ({ type }) => type === 'html',
    runner: (state, node, type) => {
      if (!node.value) return;
      state.openMark(type);
      state.addText(node.value);
      state.closeMark(type);
    },
  },
  toMarkdown: {
    match: (mark) => mark.type.name === 'raw_html',
    runner: (state, mark, node) => {
      // Edited into something else: ordinary text, escaped as needed.
      if (!RAW_HTML.test(node.text)) return false;
      state.withMark(mark, 'html', node.text);
      return true;
    },
  },
}));

/** The `@` of an escaped `\@name`: never a mention. */
export const escapedAt = $markSchema('escaped_at', () => ({
  inclusive: false,
  parseDOM: [{ tag: 'span[data-escaped-at]' }],
  toDOM: () => ['span', { 'data-escaped-at': '' }, 0],
  parseMarkdown: {
    match: ({ type }) => type === 'escapedAt',
    runner: (state, node, type) => {
      state.openMark(type);
      state.addText(node.value);
      state.closeMark(type);
    },
  },
  toMarkdown: {
    match: (mark) => mark.type.name === 'escaped_at',
    runner: (state, mark, node) => {
      state.withMark(mark, 'escapedAt', node.text);
      return true;
    },
  },
}));

// Heading ids would let text take the id of an element of the page (`main`).
const heading = headingSchema.extendSchema((prev) => (ctx) => ({
  ...prev(ctx),
  toDOM: (node) => [`h${node.attrs.level}`, ctx.get(headingAttr.key)(node), 0],
  parseDOM: [1, 2, 3, 4, 5, 6].map((level) => ({ tag: `h${level}`, attrs: { level } })),
}));

// Milkdown drops the spans of pasted cells. `wholeRows` (expressible.js) needs
// them: it limits them, and marks a row that it adds with `rowspan="0"`.
const span = (dom, name) => Number(dom.getAttribute(name) ?? 1);
const cells = [tableCellSchema, tableHeaderSchema].map((schema) => schema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    parseDOM: base.parseDOM.map((rule) => ({ ...rule, getAttrs: (dom) => ({ ...rule.getAttrs(dom), colspan: span(dom, 'colspan'), rowspan: span(dom, 'rowspan') }) })),
  };
}));

// Keep what follows the language on a code fence (```js title=x).
const codeBlock = codeBlockSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    attrs: { ...base.attrs, meta: { default: '', validate: 'string' } },
    parseDOM: [{ tag: 'pre', preserveWhitespace: 'full', getAttrs: (dom) => ({ language: dom.dataset.language ?? '' }) }],
    parseMarkdown: {
      ...base.parseMarkdown,
      runner: (state, node, type) => {
        state.openNode(type, { language: node.lang ?? '', meta: node.meta ?? '' });
        if (node.value) state.addText(node.value);
        state.closeNode();
      },
    },
    toMarkdown: {
      ...base.toMarkdown,
      runner: (state, node) => {
        const { language, meta } = node.attrs;
        state.addNode('code', undefined, node.textContent, { lang: language || null, meta: (language && meta) || null });
      },
    },
  };
});

// A link to somewhere we do not allow keeps its Markdown but is not a link here.
const link = linkSchema.extendSchema((prev) => (ctx) => ({
  ...prev(ctx),
  parseDOM: [
    {
      tag: 'a[href]',
      getAttrs: (dom) => {
        const href = dom.getAttribute('href');
        return isSafeHref(href) ? { href, title: dom.getAttribute('title') } : false;
      },
    },
  ],
  toDOM: ({ attrs: { href, title } }) => ['a', { ...(isSafeHref(href) ? { href: safeHref(href) } : {}), ...(title ? { title } : {}) }, 0],
}));

const IMAGE_ATTRS = { src: { default: '', validate: 'string' }, alt: { default: '', validate: 'string' }, title: { default: '', validate: 'string' } };
const oneLine = (text) => (text ?? '').replace(/\s*\n\s*/g, ' ');
const readImage = (dom) => ({ src: dom.dataset.src ?? dom.getAttribute('src') ?? '', alt: oneLine(dom.dataset.alt ?? dom.getAttribute('alt')), title: oneLine(dom.getAttribute('title')) });

// Never an <img src> outside the node view (views.js), which decides whether to
// load it: even a detached <img> fetches, and a remote one reveals the reader.
const image = imageSchema.extendSchema((prev) => (ctx) => ({
  ...prev(ctx),
  attrs: IMAGE_ATTRS,
  parseDOM: [
    { tag: 'span[data-src]', getAttrs: readImage },
    { tag: 'img[src]', getAttrs: (dom) => (/^data:/i.test(dom.getAttribute('src')) ? false : readImage(dom)) },
  ],
  toDOM: ({ attrs: { src, alt, title } }) => ['span', { 'data-src': src, 'data-alt': alt, ...(title ? { title } : {}) }],
}));

// The reading view breaks a line wherever the text does, so a plain line end
// (`isInline`) shows as one here too, and is what Shift+Enter writes.
const hardbreak = hardbreakSchema.extendSchema((prev) => (ctx) => ({
  ...prev(ctx),
  // `backslash`: how the author wrote a hard break, rather than with spaces.
  attrs: { isInline: { default: true, validate: 'boolean' }, backslash: { default: false, validate: 'boolean' } },
  parseDOM: [{ tag: 'br', getAttrs: ({ dataset: { hard } }) => ({ isInline: hard === undefined, backslash: hard === '\\' }) }],
  toDOM: ({ attrs: { isInline, backslash } }) => ['br', isInline ? {} : { 'data-hard': backslash ? '\\' : '' }],
  parseMarkdown: {
    match: ({ type }) => type === 'break',
    runner: (state, node, type) => void state.addNode(type, { isInline: !!node.data?.isInline, backslash: !!node.backslash }),
  },
  toMarkdown: {
    match: (node) => node.type.name === 'hardbreak',
    runner: (state, { attrs: { isInline, backslash } }) => void (isInline ? state.addNode('text', undefined, '\n') : state.addNode('break', undefined, undefined, { backslash })),
  },
}));

// ---- layout blocks -----------------------------------------------------

const plain = (names) => Object.fromEntries(names.map((name) => [name, { default: null }]));
/** Copy and paste inside the editor keeps a block: its attributes travel as JSON, checked on the way in. */
const asDom = (kind) => (node) => ['div', { 'data-layout': kind, 'data-attrs': JSON.stringify(node.attrs) }, ...(node.isAtom ? [] : [0])];
const fromDom = (kind, read = () => ({})) => [
  {
    tag: `div[data-layout="${kind}"]`,
    getAttrs: (dom) => {
      try {
        return read(JSON.parse(dom.dataset.attrs ?? '{}')) ?? false;
      } catch {
        return false;
      }
    },
  },
];
const withAttrs = (kind, given, more) => {
  const attrs = layoutAttrs(kind, given);
  return attrs && { ...attrs, ...more };
};
const isText = (...values) => values.every((v) => typeof v === 'string');
const LAYOUT = { group: 'layout', isolating: true, defining: true, selectable: true, draggable: true };

function layoutNodes() {
  const figure = $nodeSchema('layout_figure', () => ({
    ...LAYOUT,
    content: 'inline*',
    attrs: { ...plain(['align', 'width']), ...IMAGE_ATTRS },
    toDOM: asDom('figure'),
    parseDOM: fromDom('figure', ({ src, alt, title, ...rest }) => isText(src, alt, title) && withAttrs('figure', rest, { src, alt, title })),
    parseMarkdown: {
      match: ({ type }) => type === 'layoutFigure',
      runner: (state, node, type) => {
        state.openNode(type, { ...node.attrs, ...node.image });
        state.next(node.children);
        state.closeNode();
      },
    },
    toMarkdown: {
      match: (node) => node.type.name === 'layout_figure',
      runner: (state, node) => {
        const { align, width, src, alt, title } = node.attrs;
        state.openNode('layoutFigure', undefined, { attrs: { align, width }, image: { src, alt, title } });
        state.next(node.content);
        state.closeNode();
      },
    },
  }));
  const file = $nodeSchema('layout_file', () => ({
    ...LAYOUT,
    atom: true,
    attrs: { ...plain(['ref', 'view', 'width', 'align']), label: { default: '' } },
    toDOM: asDom('file'),
    parseDOM: fromDom('file', ({ label, ...rest }) => isText(label) && !!label && withAttrs('file', rest, { label })),
    parseMarkdown: {
      match: ({ type }) => type === 'layoutFile',
      runner: (state, node, type) => state.addNode(type, { ...node.attrs, label: node.label }),
    },
    toMarkdown: {
      match: (node) => node.type.name === 'layout_file',
      runner: (state, node) => {
        const { label, ...attrs } = node.attrs;
        state.addNode('layoutFile', undefined, undefined, { attrs, label });
      },
    },
  }));
  const table = $nodeSchema('layout_table', () => ({
    ...LAYOUT,
    content: 'table',
    attrs: plain(['sort', 'dir', 'type']),
    toDOM: asDom('table'),
    parseDOM: fromDom('table', (attrs) => layoutAttrs('table', attrs)),
    parseMarkdown: {
      match: ({ type }) => type === 'layoutTable',
      runner: (state, node, type) => {
        state.openNode(type, node.attrs);
        state.next(node.children);
        state.closeNode();
      },
    },
    toMarkdown: {
      match: (node) => node.type.name === 'layout_table',
      runner: (state, node) => {
        state.openNode('layoutTable', undefined, { attrs: node.attrs });
        state.next(node.content);
        state.closeNode();
      },
    },
  }));
  const container = (name, type, spec) =>
    $nodeSchema(name, () => ({
      ...LAYOUT,
      ...spec,
      toDOM: asDom(name),
      parseDOM: fromDom(name),
      parseMarkdown: {
        match: (node) => node.type === type,
        runner: (state, node, nodeType) => {
          state.openNode(nodeType);
          state.next(node.children);
          state.closeNode();
        },
      },
      toMarkdown: {
        match: (node) => node.type.name === name,
        runner: (state, node) => {
          state.openNode(type);
          state.next(node.content);
          state.closeNode();
        },
      },
    }));
  const columns = container('layout_columns', 'layoutColumns', { content: 'layout_column{2,4}', group: 'columns' });
  const column = container('layout_column', 'layoutColumn', { content: '(block | layout)+', group: '', selectable: false, draggable: false });
  return { layout_figure: figure, layout_file: file, layout_table: table, layout_columns: columns, layout_column: column };
}

// Layout blocks stand at the top level only (and in columns), as in the grammar.
const doc = $node('doc', () => ({
  content: '(block | layout | columns)+',
  parseMarkdown: { match: ({ type }) => type === 'root', runner: (state, node, type) => void state.injectRoot(node, type) },
  toMarkdown: {
    match: (node) => node.type.name === 'doc',
    runner: (state, node) => {
      // Empty paragraphs are places to type, not text.
      const written = [];
      node.forEach((child) => child.type.name === 'paragraph' && !child.content.size || written.push(child));
      state.injectRoot('root', Fragment.from(written));
    },
  },
}));

const layout = layoutNodes();

/** The schema plugin of a node that has a view of its own (views.js). */
export const viewedNode = (name) => ({ image, table: tableSchema, ...layout })[name].node;

/** Every node and mark; where two have the same name, the later one counts. */
export const nodesAndMarks = [
  ...without(commonmarkSchema, htmlAttr, htmlSchema),
  ...without(gfmSchema, footnoteDefinitionSchema, footnoteReferenceSchema),
  ...[doc, heading, codeBlock, hardbreak, link, image, rawHtml, escapedAt, ...cells, ...Object.values(layout)].flat(),
];
