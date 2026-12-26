// SPDX-License-Identifier: MPL-2.0

import { isMacPlatform } from '../lib/keymap.js';
import { isSafeHref, safeHref } from '../lib/markdown.js';
import { fileInHref } from '../lib/references.js';
import { openFile } from '../links/openFile.js';

/** What a tooltip says about the way there: a click only places the caret. */
export const howToOpen = () => `${isMacPlatform() ? '⌘' : 'Ctrl'}+click to open`;

/** Open a link of a text in another tab: the text stays. */
export function openLink(href) {
  const to = safeHref(href);
  const file = fileInHref(to);
  if (file) return void openFile(file, '', { says: true });
  if (to !== null) window.open(new URL(to, location.href).href, '_blank', 'noopener,noreferrer');
}

/**
 * What someone typed as a link's address, completed: `example.com` gets
 * `https://` and an email address `mailto:`.
 * @returns {string|null} '' for nothing typed, null for what is not an address
 */
export function linkAddress(typed) {
  const text = typed.trim();
  if (!text) return '';
  if (/\s/.test(text)) return null;
  if (/^[^\s@/:]+@[^\s@/:]+\.[^\s@/:]+$/.test(text)) return `mailto:${text}`;
  if (/^[\w-]+(\.[\w-]+)+(:\d+)?([/?#]|$)/.test(text)) return `https://${text}`;
  return /^([a-z][a-z\d+.-]*:|[/#])/i.test(text) && isSafeHref(text) ? text : null;
}
