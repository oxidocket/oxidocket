// SPDX-License-Identifier: MPL-2.0

// Safe Markdown rendering. The server stores issue descriptions and comments
// as raw Markdown (docs/ARCHITECTURE.md), so they are untrusted input.
// Three layers:
//   1. marked never passes raw HTML through: HTML blocks and inline tags are
//      rendered as escaped text.
//   2. Links and images go through a scheme allowlist when rendered.
//   3. DOMPurify sanitises the result against a strict tag/attribute
//      allowlist and re-checks every URL on the parsed DOM (where entities
//      are already decoded).
// Render the output only through components/Markdown.svelte.
import { Marked } from 'marked';
import createDOMPurify from 'dompurify';
import { stripBidi } from './text.js';
import { linkMentions, protectEscapes } from './mentions.js';

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const escape = (s = '') => String(s).replace(/[&<>"']/g, (c) => ESC[c]);

// Outside a page (tests of plain functions) no address is ours but a path.
const here = () => globalThis.location ?? { href: 'https://localhost/', origin: 'https://localhost' };

/**
 * Where a browser would go for `address`, or null if it is not an address we
 * allow: http(s), mailto, a path of ours or a fragment. Decided on the parsed
 * URL, because a browser drops tabs and line ends, trims control characters
 * and reads `\` as `/`: `/<tab>/host` is another site, not a path.
 * @returns {{ url: string, scheme: string, ours: boolean }|null} `url`: the address without what a browser drops
 */
function resolveAddress(address) {
  if (typeof address !== 'string') return null;
  const url = address.replace(/^[\0- ]+|[\0- ]+$/g, '').replace(/[\t\n\r]/g, '');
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
  return /^[/#]/.test(url) && !ours ? null : { url, scheme: to.protocol, ours };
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
 * What to show for an image: `{ src }` to load it, `{ href, label }` for a link
 * in its place, or null (alt text only). Loading a remote image tells its
 * server your IP address and when you read the text, so remote images are
 * links unless you allow them.
 */
export function imagePolicy(src, alt, remoteImages) {
  const to = safeSrc(src);
  if (!to) return null;
  if (remoteImages || to.ours) return { src: to.url };
  return { href: to.url, label: `Image: ${alt || 'untitled'} (${new URL(to.url).host})` };
}

const marked = new Marked({
  gfm: true,
  breaks: true,
  async: false,
  renderer: {
    html: ({ text }) => escape(text),
    link({ href, title, tokens }) {
      const text = this.parser.parseInline(tokens);
      const to = safeHref(href);
      if (to === null) return text;
      const t = title ? ` title="${escape(title)}"` : '';
      return `<a href="${escape(to)}"${t}>${text}</a>`;
    },
    image({ href, title, text }) {
      const show = imagePolicy(href, text, allowRemoteImages);
      if (!show) return escape(text);
      if (show.href) return `<a href="${escape(show.href)}">${escape(show.label)}</a>`;
      const t = title ? ` title="${escape(title)}"` : '';
      return `<img src="${escape(show.src)}" alt="${escape(text)}"${t}>`;
    },
  },
});

const ALLOWED_TAGS = [
  'a', 'blockquote', 'br', 'code', 'del', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'img', 'input', 'li',
  'ol', 'p', 'pre', 'strong', 'table', 'tbody', 'td', 'th', 'thead', 'tr', 'ul',
];
const ALLOWED_ATTR = ['href', 'title', 'src', 'alt', 'start', 'type', 'checked', 'disabled', 'align'];

let purify = null;
function purifier() {
  if (purify) return purify;
  purify = createDOMPurify(globalThis.window);
  purify.addHook('afterSanitizeAttributes', (node) => {
    const tag = node.nodeName;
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
      else node.setAttribute('disabled', '');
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

// Emphasis and code-span matching is superlinear in the number of delimiters
// per paragraph: 50,000 `_a` pairs take seconds. Real text never has more
// than a few dozen, so beyond this a paragraph shows its delimiters literally.
const MAX_DELIMITERS = 300;
const DELIMITER = /[_*~`]/g;

/** Escape the emphasis and code delimiters of paragraphs that have absurdly many. */
export function defuseEmphasis(source) {
  const lines = source.split('\n');
  let fence = null;
  let start = 0;
  const flush = (end) => {
    if (end <= start) return;
    let count = 0;
    for (let i = start; i < end; i++) count += (lines[i].match(DELIMITER) ?? []).length;
    if (count > MAX_DELIMITERS) for (let i = start; i < end; i++) lines[i] = lines[i].replace(DELIMITER, '\\$&');
  };
  for (let i = 0; i < lines.length; i++) {
    const marker = /^ {0,3}(`{3,}|~{3,})/.exec(lines[i])?.[1];
    if (fence) {
      if (marker && marker[0] === fence[0] && marker.length >= fence.length) {
        fence = null;
        start = i + 1;
      }
    } else if (marker) {
      flush(i);
      fence = marker;
    } else if (!lines[i].trim()) {
      flush(i);
      start = i + 1;
    }
  }
  if (!fence) flush(lines.length);
  return lines.join('\n');
}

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

/**
 * Markdown to sanitised HTML. Never throws.
 * @param {string|null|undefined} source
 * @param {{ remoteImages?: boolean, mentions?: (name: string) => any }} [opts]
 *   `remoteImages`: load https images from other sites. `mentions`: resolves a
 *   lowercased username to a user who can see the issue; those `@mentions`
 *   become chips (built as DOM nodes after sanitising), the rest stay text.
 */
export function renderMarkdown(source, { remoteImages = false, mentions } = {}) {
  if (!source) return '';
  allowRemoteImages = remoteImages;
  try {
    const render = mentions ? (src) => withMentions(sanitizeMarkdown(protectEscapes(src)), mentions) : sanitizeMarkdown;
    return renderSafely(defuseEmphasis(stripBidi(capNesting(String(source)))), render);
  } finally {
    allowRemoteImages = false;
  }
}

function sanitizeMarkdown(source) {
  const raw = marked.parse(source);
  return purifier().sanitize(raw, {
    ALLOWED_TAGS,
    ALLOWED_ATTR: [...ALLOWED_ATTR, 'target', 'rel', 'loading', 'referrerpolicy'],
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
}

/**
 * Turn resolved `@mentions` in sanitised HTML into chips. `html` is
 * DOMPurify's output; it is parsed into an inert <template> (no scripts run,
 * nothing loads) and the chips are built with createElement/textContent.
 */
function withMentions(html, lookup) {
  if (!html.includes('@')) return html;
  const t = globalThis.document.createElement('template');
  t.innerHTML = html;
  linkMentions(t.content, lookup);
  return t.innerHTML;
}
