// SPDX-License-Identifier: MPL-2.0

/** More lines than this at once take a browser seconds, and four times as long for twice as many. */
const MOST_LINES = 500;

/**
 * Put `text` in place of `from`–`to` of a text field as if typed. The browser
 * can undo that; a value that is set from outside breaks what it undoes next.
 * The caret goes after it, and the focus stays where it is.
 * @param {HTMLTextAreaElement} area @param {string} text @param {number} [from] @param {number} [to]
 * @returns {boolean} false if the value had to be set: a field in its place (`succeed`) forgets the undo steps, which are wrong now
 */
export function typeInto(area, text, from = area.selectionStart, to = area.selectionEnd) {
  if (!text && from === to) return true;
  const chosen = /** @type {HTMLElement | null} */ (document.activeElement);
  if (chosen !== area) area.focus({ preventScroll: true });
  // The browser types into the field that has the focus, whichever that is.
  const canType = document.activeElement === area && text.split('\n', MOST_LINES + 1).length <= MOST_LINES;
  area.setSelectionRange(from, to);
  // Said to be outdated, but nothing else can be undone.
  const typed = canType && !!document.execCommand?.(text ? 'insertText' : 'delete', false, text);
  if (!typed) {
    area.setRangeText(text, from, to, 'end');
    area.dispatchEvent(new Event('input', { bubbles: true }));
  }
  if (chosen && chosen !== area && chosen !== document.body && chosen !== document.activeElement) chosen.focus({ preventScroll: true });
  return typed;
}

/** What differs: `start`–`end` of `now` became `start`–`until` of `next`. @param {string} now @param {string} next */
export function difference(now, next) {
  const most = Math.min(now.length, next.length);
  let start = 0;
  while (start < most && now[start] === next[start]) start++;
  // Never half of a character.
  if (/[\uDC00-\uDFFF]/.test(now[start] ?? next[start] ?? '') || /[\uDC00-\uDFFF]/.test(next[start] ?? '')) start = Math.max(0, start - 1);
  let same = 0;
  while (same < most - start && now[now.length - 1 - same] === next[next.length - 1 - same]) same++;
  if (/[\uD800-\uDBFF]/.test(now[now.length - 1 - same] ?? '') || /[\uD800-\uDBFF]/.test(next[next.length - 1 - same] ?? '')) same = Math.max(0, same - 1);
  return { start, end: now.length - same, until: next.length - same };
}
/** Where `at` is after a change: in what changed, at its end. @param {{ start: number, end: number, until: number }} change @param {number} at */
export const movedBy = ({ start, end, until }, at) => (at <= start ? at : at >= end ? at + until - end : until);

/** Turn the text of a field into `next` as if typed: only what differs. Returns what `typeInto` does. @param {HTMLTextAreaElement} area @param {string} next */
export function typeChanges(area, next) {
  const { start, end, until } = difference(area.value, next);
  return typeInto(area, next.slice(start, until), start, end);
}

/**
 * For a text that was sent or thrown away: undo must not bring it back. Only
 * a new field forgets. Returns what gives it the text `next`, and the caret,
 * focus and height of `area`, once it stands in its place.
 * @param {HTMLTextAreaElement} area @param {string} next
 */
export function succeed(area, next) {
  const within = document.activeElement === area;
  const change = difference(area.value, next);
  const [from, to] = [area.selectionStart, area.selectionEnd].map((at) => movedBy(change, at));
  const { height } = area.style;
  const { scrollTop } = area;
  return (/** @type {HTMLTextAreaElement} */ field) => {
    field.value = next;
    field.style.height = height;
    if (!within) return;
    field.focus({ preventScroll: true });
    field.setSelectionRange(from, to);
    field.scrollTop = scrollTop;
  };
}
