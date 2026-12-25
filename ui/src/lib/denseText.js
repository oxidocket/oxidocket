// SPDX-License-Identifier: MPL-2.0

import { fenceTracker } from './codeFences.js';

// Markdown parsers match emphasis, code spans and links in more than linear
// time: a paragraph of 50,000 `_a` takes seconds. Real text never has more
// than a few dozen in one paragraph, so beyond these numbers they are ordinary
// characters. The reading view and the editor share this rule.
const LIMITS = [
  { of: '_*~`', most: 300 },
  { of: '[', most: 1000 },
];

// What ends a paragraph besides a blank line: a new list item or a heading.
// (`2.` does not; neither does anything indented four or more.)
const STARTS = /^ {0,3}(?:(?:[-*+]|1[.)]) +(?=\S)|#{1,6} )/;
const TOKEN = /\\[^]|[_*~`[]/g;

/**
 * Pass each delimiter of a paragraph that has absurdly many through `write`.
 * Escaped ones are ordinary characters already, and code blocks have none.
 * @param {string} source
 * @param {(delimiter: string) => string} write
 */
export function mapDenseDelimiters(source, write) {
  const lines = source.split('\n');
  const track = fenceTracker();
  let start = 0;
  let counts = LIMITS.map(() => 0);
  let changed = false;
  const bodyAt = (line) => STARTS.exec(line)?.[0].length ?? 0;
  const flush = (end) => {
    const over = LIMITS.filter(({ most }, i) => counts[i] > most)
      .map(({ of }) => of)
      .join('');
    if (over) {
      changed = true;
      for (let i = start; i < end; i++) {
        const at = bodyAt(lines[i]);
        lines[i] = lines[i].slice(0, at) + lines[i].slice(at).replace(TOKEN, (t) => (over.includes(t) ? write(t) : t));
      }
    }
    start = end;
    counts = LIMITS.map(() => 0);
  };
  lines.forEach((line, i) => {
    if (track(line)) {
      flush(i);
      start = i + 1;
      return;
    }
    const at = bodyAt(line);
    if (at || !line.trim()) flush(i);
    for (const [token] of line.slice(at).matchAll(TOKEN)) LIMITS.forEach(({ of }, n) => of.includes(token) && counts[n]++);
    if (line.slice(0, at).includes('#')) flush(i + 1);
  });
  flush(lines.length);
  return changed ? lines.join('\n') : source;
}

// More than this, and the rich surface answers too slowly: lines (each a node
// or more), addresses (each a decoration), and special characters in one
// paragraph (the parser's time grows with their square).
const MOST = { lines: 5000, addresses: 5000, specials: 5000 };
const ADDRESS = /@|www\.|:\/\//g;
const SPECIAL = /[\\&<!\][_*~`@]/g;
/** Quotes and lists in each other, deeper than the reading view shows them. */
const DEEP = /^(?:(?:[ \t]*(?:>|[-*+](?=[ \t])|\d{1,9}[.)](?=[ \t]))){17}|[ \t]{65,}(?:[-*+]|\d{1,9}[.)])[ \t])/;
const countOf = (line, pattern) => line.match(pattern)?.length ?? 0;

/** Whether a text is better edited as source. No text written by hand comes near. */
export function isHeavy(text) {
  let lines = 0;
  let addresses = 0;
  let specials = 0;
  for (const line of text.split('\n')) {
    if (!line.trim() || STARTS.test(line) || /^ {0,3}\|/.test(line)) specials = 0;
    addresses += countOf(line, ADDRESS);
    specials += countOf(line, SPECIAL);
    if (++lines > MOST.lines || addresses > MOST.addresses || DEEP.test(line) || specials > MOST.specials) return true;
  }
  return false;
}
