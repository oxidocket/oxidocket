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

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const escape = (s = '') => String(s).replace(/[&<>"']/g, (c) => ESC[c]);

/** Link targets we allow: http(s), mailto, same-origin paths and fragments. Never javascript:, data:, //host. */
export const isSafeHref = (u) => typeof u === 'string' && /^(?:https?:\/\/[^/\\\s]|mailto:[^\s]|\/(?![/\\])|#)/i.test(u.trim());
/** Images only over https (or same-origin), so Markdown can't load mixed content or script-bearing data: URLs. */
const isSafeSrc = (u) => typeof u === 'string' && /^(?:https:\/\/[^/\\\s]|\/(?![/\\]))/i.test(u.trim());

const marked = new Marked({
  gfm: true,
  breaks: true,
  async: false,
  renderer: {
    html: ({ text }) => escape(text),
    link({ href, title, tokens }) {
      const text = this.parser.parseInline(tokens);
      if (!isSafeHref(href)) return text;
      const t = title ? ` title="${escape(title)}"` : '';
      return `<a href="${escape(href.trim())}"${t}>${text}</a>`;
    },
    image({ href, title, text }) {
      if (!isSafeSrc(href)) return escape(text);
      // Loading a remote image tells its server your IP address and when you
      // read the issue, so remote images are links unless you allow them.
      if (!allowRemoteImages && /^https:/i.test(href.trim())) {
        const host = new URL(href.trim()).host;
        return `<a href="${escape(href.trim())}">${escape(`Image: ${text || 'untitled'} (${host})`)}</a>`;
      }
      const t = title ? ` title="${escape(title)}"` : '';
      return `<img src="${escape(href.trim())}" alt="${escape(text)}"${t}>`;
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
      if (!isSafeHref(node.getAttribute('href'))) node.removeAttribute('href');
      else if (!node.getAttribute('href').startsWith('#')) {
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
 * @param {{ remoteImages?: boolean }} [opts] load https images from other sites
 */
export function renderMarkdown(source, { remoteImages = false } = {}) {
  if (!source) return '';
  allowRemoteImages = remoteImages;
  try {
    return renderSafely(stripBidi(capNesting(String(source))), sanitizeMarkdown);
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
