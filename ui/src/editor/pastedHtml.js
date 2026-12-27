// SPDX-License-Identifier: MPL-2.0

// HTML from the clipboard, or dropped, before the editor reads it. What comes
// from a text of ours is what its author wrote again: no title, status or
// tooltip of a chip is frozen in the text, and links inside the app work on
// any address the app may have.
import { ADDED_TO_FILES } from '../lib/attachments.js';
import { asWritten } from '../lib/referenceChips.js';

/** The address without our site, or null if it is not ours or would be another without it. */
function pathOf(href) {
  if (!/^https?:/i.test(href)) return null;
  let to;
  try {
    to = new URL(href);
  } catch {
    return null;
  }
  if (to.origin !== location.origin || to.username || to.password || to.pathname.startsWith('//')) return null;
  return to.pathname + to.search + to.hash;
}

/** @param {string} html @returns {string} */
export function cleanPasted(html) {
  if (!/<a\s/i.test(html)) return html;
  // Inert: no scripts run and nothing loads.
  const box = document.createElement('template');
  box.innerHTML = html;
  for (const a of asWritten(box.content).querySelectorAll('a[href]')) {
    const href = a.getAttribute('href');
    const path = pathOf(href);
    if (path && a.textContent.trim() !== href) a.setAttribute('href', path);
  }
  for (const added of box.content.querySelectorAll(ADDED_TO_FILES)) added.remove();
  return box.innerHTML;
}
