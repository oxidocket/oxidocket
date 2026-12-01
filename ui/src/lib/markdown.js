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

/**
 * Markdown to sanitised HTML.
 * @param {string|null|undefined} source
 */
export function renderMarkdown(source) {
  if (!source) return '';
  const raw = marked.parse(String(source));
  return purifier().sanitize(raw, {
    ALLOWED_TAGS,
    ALLOWED_ATTR: [...ALLOWED_ATTR, 'target', 'rel', 'loading', 'referrerpolicy'],
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
}
