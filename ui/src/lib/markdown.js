// SPDX-License-Identifier: MPL-2.0

// Safe Markdown rendering. The server stores issue descriptions and comments
// as raw Markdown (docs/ARCHITECTURE.md), so they are untrusted input.
// Three layers:
//   1. marked never passes raw HTML through: HTML blocks and inline tags are
//      rendered as escaped text.
//   2. Links and images go through a scheme allowlist when rendered.
//   3. DOMPurify sanitises the result against a strict tag/attribute
//      allowlist. What is left to do is done on its DOM (`finish`), and the
//      last step checks every address as it stands there. Nothing may change
//      the HTML after that: `/x/evil.example` without its `x` is another site.
// Into the page comes only what `trustedMarkdown` gives, through issues/Markdown.svelte.
import { Lexer, Marked, Renderer, Tokenizer } from 'marked';
import createDOMPurify from 'dompurify';
import { decodeReferences, stripBidi } from './text.js';
import { mapDenseDelimiters } from './denseText.js';
import { parseAroundBlocks } from './layoutBlocks.js';
import { extensionOf } from './fileNames.js';
import { FILTER_FROM, sortOrder } from './tableSort.js';
import { ESCAPED_AT, linkMentions } from './mentions.js';
import { createPolicy } from './trustedTypes.js';

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const escape = (s = '') => String(s).replace(/[&<>"']/g, (c) => ESC[c]);

// Outside a page (tests of plain functions) no address is ours but a path.
const here = () => globalThis.location ?? { href: 'https://localhost/', origin: 'https://localhost' };

/**
 * Where a browser would go for `address`, or null if it is not an address we
 * allow: http(s), mailto, a path of ours or a fragment. Decided on the parsed
 * URL, because a browser drops tabs and line ends, trims control characters
 * and reads `\` as `/`: `/<tab>/host` is another site, not a path. What we take
 * out of texts goes first, so it is judged as it will be.
 * @returns {{ url: string, scheme: string, ours: boolean }|null} `url`: the address without what a browser drops, the only one to use
 */
function resolveAddress(address) {
  if (typeof address !== 'string') return null;
  const url = stripBidi(address).replace(/^[\0- ]+|[\0- ]+$/g, '').replace(/[\t\n\r]/g, '');
  if (!/^(?:https?:\/\/[^/\\]|mailto:[^\s]|\/|#)/i.test(url)) return null;
  let to;
  try {
    to = new URL(url, here().href);
  } catch {
    return null;
  }
  // `https://good.example@evil.example` goes to evil.example.
  if (to.username || to.password) return null;
  const ours = to.origin === here().origin;
  if (/^[/#]/.test(url) && !ours) return null;
  if (to.protocol === 'mailto:') return { url, scheme: to.protocol, ours };
  // The host as the browser reads it, and `https://evil.example\@good.example` as the path at evil.example that it is.
  const read = url.replace(/^[^?#]*/, (path) => path.replaceAll('\\', '/')).replace(/^https?:\/\/[^/?#]*/i, `${to.protocol}//${to.host}`);
  return { url: read, scheme: to.protocol, ours };
}

/** The address of a link we allow, as the browser reads it, or null. */
export const safeHref = (address) => resolveAddress(address)?.url ?? null;
export const isSafeHref = (address) => safeHref(address) !== null;

/** An image's address: ours, or over https, so Markdown can't load mixed content or script-bearing data: URLs. */
function safeSrc(address) {
  const to = resolveAddress(address);
  return to && (to.ours || to.scheme === 'https:') ? to : null;
}
export const isSafeSrc = (address) => safeSrc(address) !== null;

/**
 * What to show for an image: `{ src }` to load it, `{ href, name, host }` for a
 * link in its place, or null (alt text only). The host has to stand apart from
 * the name (`<bdi>`), so that no letters written from the right move it. Loading a remote image tells its
 * server your IP address and when you read the text, so remote images are
 * links unless you allow them.
 */
export function imagePolicy(src, alt, remoteImages) {
  const to = safeSrc(src);
  if (!to) return null;
  if (remoteImages || to.ours) return { src: to.url };
  return { href: to.url, name: alt || 'untitled', host: new URL(to.url).host };
}

const marked = new Marked({
  gfm: true,
  breaks: true,
  async: false,
  renderer: {
    html: ({ text }) => escape(text),
    link({ href, title, tokens }) {
      const text = this.parser.parseInline(tokens);
      const to = safeHref(decodeReferences(href));
      if (to === null) return text;
      const t = title ? ` title="${escape(decodeReferences(title))}"` : '';
      return `<a href="${escape(to)}"${t}>${text}</a>`;
    },
    image({ href, title, tokens }) {
      const alt = plain(tokens);
      const show = imagePolicy(decodeReferences(href), alt, allowRemoteImages);
      if (!show) return escape(alt);
      if (show.href) return `<a href="${escape(show.href)}">Image: <bdi>${escape(show.name)}</bdi> (<bdi>${escape(show.host)}</bdi>)</a>`;
      const t = title ? ` title="${escape(decodeReferences(title))}"` : '';
      return `<img src="${escape(show.src)}" alt="${escape(alt)}"${t}>`;
    },
    table(token) {
      // The room for a filter is there before the filter (styles/markdown.css).
      return `<div class="md-grid${token.rows.length >= FILTER_FROM ? ' md-filterable' : ''}">${Renderer.prototype.table.call(this, token)}</div>`;
    },
    // `2026-01-31` and `OXI-12` are one word, also in a narrow column.
    tablecell(token) {
      const html = Renderer.prototype.tablecell.call(this, token);
      return /^(?=.{3,20}$)[\p{L}\d./:]+(?:-[\p{L}\d./:]+)+$/u.test(token.text) ? html.replace(/^<t[hd]/, '$& class="md-word"') : html;
    },
    // `false`: as marked does it.
    text: ({ type, text }) => markEscapes && type === 'escape' && text === '@' && ESCAPED_AT,
  },
  extensions: [{ name: 'layout', renderer: ({ block, links }) => renderBlock(block, links) }],
});

/** `~` is punctuation beside `*` as well, as in CommonMark and in the editor: `**[a](/b)**~~c~~` is bold. */
class Strict extends Tokenizer {
  #masked = ['', ''];
  emStrong(src, masked, previous) {
    if (!/^[*_]/.test(src)) return undefined;
    if (this.#masked[0] !== masked) this.#masked = [masked, masked.replaceAll('~', '!')];
    return super.emStrong(src, this.#masked[1], previous === '~' ? '!' : previous);
  }
}
/** What reads `text`. `links`: reference definitions of the text around it. */
function lexerFor(text, links) {
  // Not for every text: with a tokenizer of its own, marked is slow on many `[`.
  const lexer = new Lexer(text.includes('~') ? { ...marked.defaults, tokenizer: new Strict(marked.defaults) } : marked.defaults);
  Object.assign(lexer.tokens.links, links);
  return lexer;
}

/** Markdown to (unsanitized) HTML, layout blocks included. `links`: reference definitions of the text around it. */
function toHtml(source, links = {}, nested = false) {
  const { parsed, blocks } = parseAroundBlocks(
    source,
    (text) => {
      const tokens = lexerFor(text, links).lex(text);
      const breaks = new Map();
      let offset = 0;
      tokens.forEach((token, i) => {
        if (token.type === 'hr') breaks.set(offset + token.raw.search(/\S/), i);
        offset += token.raw.length;
      });
      return { tokens, breaks };
    },
    { columns: !nested },
  );
  const { tokens, breaks } = parsed;
  for (const block of blocks) tokens[breaks.get(block.at)] = { type: 'layout', raw: '', block, links: tokens.links };
  return marked.parser(tokens);
}

const inline = (text, links) => marked.Parser.parseInline(lexerFor(text, links).inlineTokens(text), marked.defaults);

const placed = ({ align, width }) => `md-align-${align} md-w-${width}`;

function renderBlock(block, links) {
  switch (block.kind) {
    case 'figure': {
      const caption = block.caption ? `<figcaption>${inline(block.caption, links)}</figcaption>` : '';
      return `<figure class="md-figure ${placed(block.attrs)}">${inline(block.image, links)}${caption}</figure>`;
    }
    case 'file': {
      const { ref, view } = block.attrs;
      const link = `<a href="/api/v1/attachments/${ref}/content"><span class="md-file-type">${escape(extensionOf(block.label))}</span><span class="md-file-name">${escape(block.label)}</span></a>`;
      return `<div class="md-file md-view-${view} ${placed(block.attrs)}">${link}</div>`;
    }
    case 'table':
      return `<div class="md-table">${sortedTable(block, links)}</div>`;
    default:
      return `<div class="md-columns md-cols-${block.columns.length}">${block.columns.map((c) => `<div class="md-column">${toHtml(c, links, true)}</div>`).join('')}</div>`;
  }
}

/** The block's table with its rows in the saved default order. Readers' own sorting comes on top of this. */
function sortedTable({ table, attrs }, links) {
  const tokens = lexerFor(table, links).lex(table);
  const token = tokens[0];
  if (attrs.sort == null || token?.type !== 'table') return marked.parser(tokens);
  const column = attrs.sort - 1;
  token.rows = sortOrder(token.rows.map((row) => plain(row[column].tokens)), attrs).map((i) => token.rows[i]);
  const html = marked.parser(tokens);
  let n = -1;
  const by = `aria-sort="${attrs.dir === 'asc' ? 'ascending' : 'descending'}" class="md-by-${attrs.type}"`;
  return html.replace(/<th(?: class="md-word")?(?=[ >])/g, (th) => (++n === column ? `<th ${by}` : th));
}

const textIn = (tokens) => tokens.map((t) => (t.tokens ? textIn(t.tokens) : (t.text ?? ''))).join('');
/** What tokens say, without their formatting. */
const plain = (tokens) => decodeReferences(textIn(tokens));

const ALLOWED_TAGS = [
  'a', 'bdi', 'blockquote', 'br', 'code', 'del', 'div', 'em', 'figcaption', 'figure', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'img', 'input', 'li',
  'ol', 'p', 'pre', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead', 'tr', 'ul',
];
const ALLOWED_ATTR = ['href', 'title', 'src', 'alt', 'start', 'type', 'checked', 'disabled', 'align', 'class', 'aria-sort'];
// The only classes that survive: those of our own layout blocks. Users cannot write any.
const LAYOUT_CLASS = /^md-(?:figure|table|grid|filterable|word|by-(?:text|number|date)|columns?|cols-[234]|file(?:-type|-name)?|view-(?:card|preview)|align-(?:left|center|right|full)|w-(?:25|33|50|66|75|100))$/;

let purify = null;
function purifier() {
  if (purify) return purify;
  purify = createDOMPurify(globalThis.window);
  purify.addHook('afterSanitizeAttributes', (node) => {
    const tag = node.nodeName;
    if (node.hasAttribute('class') && ![...node.classList].every((c) => LAYOUT_CLASS.test(c))) node.removeAttribute('class');
    if (tag === 'A') {
      const to = safeHref(node.getAttribute('href'));
      if (to === null) node.removeAttribute('href');
      else if (!to.startsWith('#')) {
        node.setAttribute('target', '_blank');
        node.setAttribute('rel', 'noopener noreferrer nofollow');
      }
    } else if (tag === 'IMG') {
      if (!isSafeSrc(node.getAttribute('src'))) node.removeAttribute('src');
      node.setAttribute('loading', 'lazy');
      node.setAttribute('referrerpolicy', 'no-referrer');
    } else if (tag === 'INPUT') {
      // Only GFM task-list checkboxes, and never interactive.
      if (node.getAttribute('type') !== 'checkbox') node.remove();
      else {
        node.setAttribute('disabled', '');
        // Its text comes next, and is not read twice.
        node.setAttribute('aria-label', node.hasAttribute('checked') ? 'Done' : 'To do');
      }
    }
  });
  return purify;
}

// Deep nesting (thousands of `> ` or `- `) would overflow the parser's stack.
// No real text nests deeper than this, so extra levels are flattened.
const MAX_DEPTH = 16;
const MAX_INDENT = 64;
const MARKER = /^(?:>|[-*+](?=[ \t])|\d{1,9}[.)](?=[ \t]))[ \t]*/;

/** Limit each line's leading quote/list markers and indentation, keeping its text. */
export function capNesting(source) {
  return source
    .split('\n')
    .map((line) => {
      let ws = /^[ \t]*/.exec(line)[0];
      let rest = line.slice(ws.length);
      if (ws.length > MAX_INDENT) ws = ws.slice(0, MAX_INDENT);
      let kept = '';
      let depth = 0;
      let m;
      while ((m = MARKER.exec(rest))) {
        if (depth++ < MAX_DEPTH) kept += m[0];
        rest = rest.slice(m[0].length);
      }
      return ws + kept + rest;
    })
    .join('\n');
}

/** Escape the delimiters of paragraphs that have absurdly many: they show as they are written. */
export const defuseEmphasis = (source) => mapDenseDelimiters(source, (c) => `\\${c}`);

/** Run a renderer, falling back to the escaped source if it fails. */
export function renderSafely(source, render) {
  try {
    return render(source);
  } catch (e) {
    console.warn('Markdown could not be rendered; showing it as text.', e);
    return `<pre class="markdown-fallback">${escape(source)}</pre>`;
  }
}

// Set for the duration of one (synchronous) render.
let allowRemoteImages = false;
let markEscapes = false;

/**
 * Markdown to sanitised HTML. Never throws.
 * @param {string|null|undefined} source
 * @param {{ remoteImages?: boolean, images?: boolean, mentions?: (name: string) => any, address?: (address: string) => string|null }} [opts]
 *   `remoteImages`: load https images from other sites. `images`: false leaves
 *   all images out. `mentions`: resolves a
 *   lowercased username to a user who can see the issue; those `@mentions`
 *   become chips (built as DOM nodes after sanitising), the rest stay text.
 *   `address`: gives another address for a link or an image, or null for none.
 */
export function renderMarkdown(source, { remoteImages = false, images = true, mentions, address } = {}) {
  if (!source) return '';
  allowRemoteImages = remoteImages;
  markEscapes = !!mentions;
  try {
    return renderSafely(defuseEmphasis(stripBidi(capNesting(String(source).replace(/\r\n?/g, '\n')))), (text) => finish(sanitize(text), { images, mentions, address }));
  } finally {
    allowRemoteImages = markEscapes = false;
  }
}

const policy = createPolicy('oxidocket-markdown', { createHTML: renderMarkdown });
/**
 * What `renderMarkdown` gives, as the browser takes it for the page. The policy
 * takes the Markdown and not HTML, so no other string becomes HTML here.
 * @param {string|null|undefined} source
 * @param {Parameters<typeof renderMarkdown>[1]} [opts]
 */
export const trustedMarkdown = (source, opts) => policy.createHTML(source ?? '', opts);

/** @returns {DocumentFragment} */
function sanitize(source) {
  const raw = toHtml(source);
  return purifier().sanitize(raw, {
    ALLOWED_TAGS,
    ALLOWED_ATTR: [...ALLOWED_ATTR, 'target', 'rel', 'loading', 'referrerpolicy'],
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
    RETURN_DOM_FRAGMENT: true,
  });
}

/**
 * The HTML of what DOMPurify let through. All in an inert <template>, where no
 * scripts run and nothing loads. Mentions of people who are found become chips
 * (createElement and textContent), and the words lose the characters that turn
 * text around: `&#x202e;` is one only now.
 */
function finish(sanitized, { images, mentions, address }) {
  const holder = globalThis.document.createElement('template');
  holder.content.append(sanitized);
  if (!images) for (const image of holder.content.querySelectorAll('img')) image.remove();
  const walker = holder.ownerDocument.createTreeWalker(holder.content, 5 /* NodeFilter.SHOW_ELEMENT | SHOW_TEXT */);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.nodeType === 3) {
      const text = stripBidi(node.data);
      if (text !== node.data) node.data = text;
    } else for (const name of ['title', 'alt']) if (node.hasAttribute(name)) node.setAttribute(name, stripBidi(node.getAttribute(name)));
  }
  if (mentions) linkMentions(holder.content, mentions);
  if (address) replaceAddresses(holder.content, address);
  checkAddresses(holder.content);
  return holder.innerHTML;
}

/** Another address for some, or none (null): what comes out is checked like the rest. */
function replaceAddresses(dom, address) {
  for (const name of ['href', 'src']) {
    for (const el of dom.querySelectorAll(`[${name}]`)) {
      const to = address(el.getAttribute(name));
      if (to === null) el.removeAttribute(name);
      else el.setAttribute(name, to);
    }
  }
}

/** Always the last step: take away every address that is not, letter by letter, one we allow where it stands. */
function checkAddresses(dom) {
  for (const el of dom.querySelectorAll('[href], [src]')) {
    const href = el.getAttribute('href');
    if (href !== null && (el.nodeName !== 'A' || safeHref(href) !== href)) el.removeAttribute('href');
    const src = el.getAttribute('src');
    if (src === null) continue;
    const to = el.nodeName === 'IMG' ? safeSrc(src) : null;
    if (to?.url !== src || !(to.ours || allowRemoteImages)) el.removeAttribute('src');
  }
}
