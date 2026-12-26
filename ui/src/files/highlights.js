// SPDX-License-Identifier: MPL-2.0

// Marks for the words someone searched for, with the CSS Custom Highlight API:
// the text layer itself stays as it is. A browser without it only goes there.
import { piecesOf } from './findText.js';

/** The highlight called `name`, shared by all documents on the page. */
function highlight(name) {
  if (!globalThis.CSS?.highlights) return null;
  if (!CSS.highlights.has(name)) CSS.highlights.set(name, new Highlight());
  return CSS.highlights.get(name);
}

/**
 * Mark `hits` on a page and tell `onfound` where the one to show is.
 * @param {import('./findText.js').PageText & { pieces: HTMLElement[] }} text
 * @param {import('./findText.js').Hit[]} hits
 * @param {import('./findText.js').Hit|null|undefined} found
 * @param {(place: DOMRect) => void} onfound
 * @returns {() => void} take the marks away
 */
export function paintHits(text, hits, found, onfound) {
  const lengths = text.pieces.map((p) => p.textContent.length);
  const painted = [];
  for (const hit of hits) {
    const marks = highlight(hit === found ? 'pdf-found' : 'pdf-hits');
    let first = true;
    for (const { piece, from, to } of piecesOf(text, lengths, hit)) {
      const node = text.pieces[piece].firstChild;
      if (!node) continue;
      const range = new Range();
      range.setStart(node, from);
      range.setEnd(node, to);
      marks?.add(range);
      painted.push([marks, range]);
      if (hit === found && first) onfound(range.getBoundingClientRect());
      first = false;
    }
  }
  return () => painted.forEach(([marks, range]) => marks?.delete(range));
}
