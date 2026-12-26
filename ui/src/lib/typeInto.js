// SPDX-License-Identifier: MPL-2.0

/**
 * Put `text` in place of `from`–`to` of a text field as if typed. The browser
 * can undo that; a value that is set from outside breaks what it undoes next.
 * The caret goes after it, and the focus stays where it is.
 * @param {HTMLTextAreaElement} area @param {string} text @param {number} [from] @param {number} [to]
 */
export function typeInto(area, text, from = area.selectionStart, to = area.selectionEnd) {
  if (!text && from === to) return;
  const chosen = /** @type {HTMLElement | null} */ (document.activeElement);
  if (chosen !== area) area.focus({ preventScroll: true });
  area.setSelectionRange(from, to);
  // Said to be outdated, but nothing else can be undone.
  if (!document.execCommand?.(text ? 'insertText' : 'delete', false, text)) {
    area.setRangeText(text, from, to, 'end');
    area.dispatchEvent(new Event('input', { bubbles: true }));
  }
  if (chosen && chosen !== area && chosen !== document.body) chosen.focus({ preventScroll: true });
}

/** Turn the text of a field into `next` as if typed: only what differs. @param {HTMLTextAreaElement} area @param {string} next */
export function typeChanges(area, next) {
  const now = area.value;
  const most = Math.min(now.length, next.length);
  let start = 0;
  while (start < most && now[start] === next[start]) start++;
  // Never half of a character.
  if (/[\uDC00-\uDFFF]/.test(now[start] ?? next[start] ?? '') || /[\uDC00-\uDFFF]/.test(next[start] ?? '')) start = Math.max(0, start - 1);
  let end = 0;
  while (end < most - start && now[now.length - 1 - end] === next[next.length - 1 - end]) end++;
  if (/[\uD800-\uDBFF]/.test(now[now.length - 1 - end] ?? '') || /[\uD800-\uDBFF]/.test(next[next.length - 1 - end] ?? '')) end = Math.max(0, end - 1);
  typeInto(area, next.slice(start, next.length - end), start, now.length - end);
}
