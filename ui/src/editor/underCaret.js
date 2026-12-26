// SPDX-License-Identifier: MPL-2.0

/**
 * Where something stands that belongs to the caret: under it, and inside `box` on both sides, also when its width changes.
 * @param {{ left: number, bottom: number }} caret @param {DOMRect} box what it is placed in @param {number} room how wide it may get
 */
export const underCaret = (caret, box, room) => `left: max(8px, min(${caret.left - box.left}px, 100% - ${room + 8}px)); top: ${caret.bottom - box.top + 6}px`;

// (`font` is empty where font features are set.)
const LOOKS = ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'fontFeatureSettings', 'fontVariationSettings', 'letterSpacing', 'lineHeight', 'padding', 'tabSize', 'textIndent', 'direction'];
/** Where the caret of a text field is, or the edge of the field nearest to it. The browser does not say, so the text before it is set once more. @param {HTMLTextAreaElement} area */
export function caretIn(area) {
  const [copy, mark] = [document.createElement('div'), document.createElement('span')];
  const looks = getComputedStyle(area);
  for (const name of LOOKS) copy.style[name] = looks[name];
  Object.assign(copy.style, { position: 'absolute', top: 0, left: 0, width: `${area.clientWidth}px`, visibility: 'hidden', whiteSpace: 'pre-wrap', overflowWrap: 'break-word' });
  // The rest of the word: it goes to the next line as a whole.
  mark.textContent = /^\S*/.exec(area.value.slice(area.selectionStart, area.selectionStart + 100))[0] || '\u200b';
  copy.append(area.value.slice(0, area.selectionStart), mark);
  document.body.append(copy);
  const { offsetLeft, offsetTop } = mark;
  const height = parseFloat(looks.lineHeight) || mark.offsetHeight;
  copy.remove();
  const field = area.getBoundingClientRect();
  const inside = (y) => Math.min(Math.max(field.top + y - area.scrollTop, field.top), field.bottom);
  return { left: field.left + offsetLeft, top: inside(offsetTop), bottom: inside(offsetTop + height) };
}
