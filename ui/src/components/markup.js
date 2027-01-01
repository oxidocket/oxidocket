// SPDX-License-Identifier: MPL-2.0

// Our own drawings as markup for the page: icons by name, and the logo. The
// policy takes a name and not markup, so no other string becomes HTML here.
import rawMark from '../assets/oxidocket-mark.svg?raw';
import { createPolicy } from '../lib/trustedTypes.js';
import { icons } from './icons.js';

// Decorative inside the logo: the wordmark text (or the label) names it.
const mark = rawMark
  .replace(/<title[^>]*>.*?<\/title>/s, '')
  .replace(/<!--.*?-->/gs, '')
  .replace(/role="img" aria-labelledby="[^"]*"/, 'aria-hidden="true" focusable="false"');

const LOGO = '(logo)';
const policy = createPolicy('oxidocket-markup', { createHTML: (name) => (name === LOGO ? mark : Object.hasOwn(icons, name) ? icons[name] : '') });

/** Each drawing is made once, so an icon that stays the same is not drawn again. */
const made = new Map();
/** What is inside the `<svg>` of an icon, or of `fallback` (a name in our code) where there is none of that name. */
export function iconMarkup(name, fallback = '') {
  const known = Object.hasOwn(icons, name) ? name : fallback;
  if (!made.has(known)) made.set(known, policy.createHTML(known));
  return made.get(known);
}
export const logoMarkup = policy.createHTML(LOGO);

/** An icon as an element, for what is built without Svelte. */
export function iconElement(name, attributes = {}) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  for (const [key, value] of Object.entries({ viewBox: '0 0 24 24', 'aria-hidden': 'true', focusable: 'false', ...attributes })) svg.setAttribute(key, value);
  svg.innerHTML = iconMarkup(name);
  return svg;
}
