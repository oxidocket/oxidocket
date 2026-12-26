// SPDX-License-Identifier: MPL-2.0

// Web and email addresses written as plain text. Every character is looked at
// a bounded number of times, whatever the text: the editor runs this on text
// anyone can write. (One pattern for an email address would try every
// character of a long word as its start.)

// Only what the reading view links: a host starts with one of these.
const URL_START = /(?:https?:\/\/|www\.)[a-z\d-][^\s<]*/gi;
const LOCAL = /[\p{L}\p{N}\p{M}._%+-]/u;
const DOMAIN = /[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+/uy;

/** The email addresses in `text` between `from` and `to`. */
function* emails(text, from, to) {
  let floor = from;
  for (let at = text.indexOf('@', from); at !== -1 && at < to; at = text.indexOf('@', at + 1)) {
    let start = at;
    while (start > floor) {
      const low = text.charCodeAt(start - 1);
      const width = low >= 0xdc00 && low <= 0xdfff && start - 2 >= floor ? 2 : 1;
      if (!LOCAL.test(text.slice(start - width, start))) break;
      start -= width;
    }
    floor = at + 1;
    if (start === at) continue;
    DOMAIN.lastIndex = at + 1;
    const domain = DOMAIN.exec(text);
    if (!domain || domain.index + domain[0].length > to) continue;
    floor = at + 1 + domain[0].length;
    yield { start, end: floor };
  }
}

/**
 * The addresses in `text`, in order.
 * @returns {Generator<{ start: number, end: number }>}
 */
export function* bareLinks(text) {
  let at = 0;
  for (const url of text.matchAll(URL_START)) {
    yield* emails(text, at, url.index);
    at = url.index + url[0].length;
    yield { start: url.index, end: at };
  }
  yield* emails(text, at, text.length);
}

/** The same as readers see them: without the punctuation after them. @returns {Generator<{ start: number, end: number }>} */
export function* linkedAddresses(text) {
  for (const { start, end } of bareLinks(text)) yield { start, end: trimBack(text, end, '.,:;!?\'")]*_~') };
}

/** Whether all of `text` is one address. */
export function isBareLink(text) {
  const { value } = bareLinks(text).next();
  return value?.start === 0 && value.end === text.length;
}

/** `end` without the characters of `set` before it. */
export function trimBack(text, end, set) {
  while (end > 0 && set.includes(text[end - 1])) end--;
  return end;
}
