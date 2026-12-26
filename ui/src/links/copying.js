// SPDX-License-Identifier: MPL-2.0

// What someone copies from a rendered text with chips is what its author
// wrote, not the titles and status that show there (lib/referenceChips.js).
// A text without chips is left to the browser.
import { asWritten } from '../lib/referenceChips.js';
import { isExtra, linesOf, plainOf } from '../pages/selection.js';

/** What of the surroundings goes with a part: a word stays bold, an item in its list. */
const AROUND = new Set(['STRONG', 'EM', 'DEL', 'CODE', 'A', 'UL', 'OL', 'TR', 'TBODY', 'THEAD', 'TABLE']);

/** @param {Range} range */
function copyOf(range) {
  const copy = range.cloneContents();
  for (let at = range.commonAncestorContainer; at; at = at.parentNode) {
    if (at.nodeType === Node.TEXT_NODE || at.nodeName === 'SPAN') continue;
    if (!AROUND.has(at.nodeName)) break;
    const around = at.cloneNode(false);
    around.append(copy);
    copy.append(around);
  }
  return copy;
}

/** @param {ClipboardEvent} e */
function onCopy(e) {
  const selection = getSelection();
  if (e.defaultPrevented || !e.clipboardData || !selection?.rangeCount || selection.isCollapsed) return;
  if (/** @type {Element} */ (e.target).closest?.('input, textarea, [contenteditable="true"]')) return;
  const range = selection.getRangeAt(0);
  const holder = document.createElement('div');
  if (range.commonAncestorContainer.nodeType === Node.TEXT_NODE && range.commonAncestorContainer.parentElement.closest('[data-written]')) {
    // A word in a chip is that word.
    holder.textContent = selection.toString();
    e.clipboardData.setData('text/plain', holder.textContent);
  } else {
    const copy = copyOf(range);
    if (!copy.querySelector('.ref')) return;
    holder.append(asWritten(copy));
    for (const node of holder.querySelectorAll('*')) if (isExtra(node)) node.remove();
    e.clipboardData.setData('text/plain', plainOf(linesOf(holder)));
    // Other programs do not know where `/p/…` is.
    for (const a of holder.querySelectorAll('a')) if (a.href) a.setAttribute('href', a.href);
  }
  e.clipboardData.setData('text/html', holder.innerHTML);
  e.preventDefault();
}
globalThis.document?.addEventListener('copy', onCopy);
