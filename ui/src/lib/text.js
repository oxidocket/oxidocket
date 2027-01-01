// SPDX-License-Identifier: MPL-2.0

// Text hygiene for user-written strings shown in the UI.
import { parsePart } from './parseHtml.js';

// Bidi embedding/override/isolate controls can make "pay folder" read as
// something else ("Trojan Source"). Ordinary RTL letters are untouched.
const BIDI_CONTROLS = /[‪-‮⁦-⁩]/g;

/** Remove invisible bidi controls from user text. Non-strings pass through. */
export const stripBidi = (s) => (typeof s === 'string' ? s.replace(BIDI_CONTROLS, '') : s);

/**
 * The characters that character references (`&amp;`, `&#9;`) stand for, once
 * and only once: `&amp;#9;` is the text `&#9;`. marked leaves them in
 * addresses, titles and image names, where they must be read before anything
 * is checked.
 */
export function decodeReferences(s) {
  if (!s.includes('&')) return s;
  const read = new Map();
  return s.replace(/&(?:#\d{1,7}|#[xX][\da-fA-F]{1,6}|[a-zA-Z][a-zA-Z\d]{1,40});/g, (ref) => {
    if (!read.has(ref)) {
      const said = parsePart(ref).content.textContent.replace('\r', '\n');
      // `&notit;` is no reference, though a browser reads the `&not` in it.
      read.set(ref, said.endsWith(';') && ref !== '&semi;' && !ref.startsWith('&#') ? ref : said);
    }
    return read.get(ref);
  });
}

/** "a", "a and b", "a, b and 3 more". @param {string[]} names */
export function inWords(names, most = 3) {
  const shown = names.length > most ? [...names.slice(0, most - 1), `${names.length - most + 1} more`] : names;
  return [shown.slice(0, -1).join(', '), shown.at(-1)].filter(Boolean).join(' and ');
}

// Titles are short and stand among other words, so more goes: soft hyphens,
// zero-width spaces, directional marks, byte order marks and tags. The joiners
// stay: some languages and emoji need them.
const HIDDEN = /[\u00AD\u061C\u180E\u200B\u200E\u200F\u202A-\u202E\u2060-\u206F\uFEFF\uFFF9-\uFFFB\u{E0000}-\u{E007F}]/u;
/** The flags of England, Scotland and Wales: a black flag, and tags that say which. Only these: other tags could hide any text. */
const FLAG = /\u{1F3F4}\u{E0067}\u{E0062}(?:\u{E0065}\u{E006E}\u{E0067}|\u{E0073}\u{E0063}\u{E0074}|\u{E0077}\u{E006C}\u{E0073})\u{E007F}/u;
const FLAG_OR_HIDDEN = new RegExp(`(${FLAG.source})|${HIDDEN.source}`, 'gu');
/** Spaces, and letters and marks that look like one or like nothing. */
const BLANK = /^(?:[\s\u034F\u115F\u1160\u17B4\u17B5\u180B-\u180F\u200C\u200D\u2800\u3164\uFFA0]|[\uFE00-\uFE0F]|[\u{E0100}-\u{E01EF}])*$/u;

/** The title of a page or an issue as the server keeps it (`clean_title` in work/mod.rs); empty when there is nothing to see. */
export function cleanTitle(title) {
  const shown = title.replace(FLAG_OR_HIDDEN, (_, flag) => flag ?? '');
  return BLANK.test(shown) ? '' : shown.trim();
}
