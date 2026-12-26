// SPDX-License-Identifier: MPL-2.0

// Places in text: XMP, and what else programs write about a photo.
//
// The text comes from a stranger and can be 25 MB long. So everything here
// reads it once, from start to end. A pattern that can start at every
// character must end after a few: `<[^>]*>` over a row of `<` takes the square
// of its length.
import { latin, need } from './bytes.js';

const NAMES = '(?:G[Pp][Ss](?!VersionID|TimeStamp|DateStamp|MapDatum|Differential)\\w{0,40}|[Ll]at|[Ll]ong?|(?:[Dd]ecimal|[Vv]erbatim)?(?:[Ll]atitude|[Ll]ongitude)|cellid|cgi|lac|mcc|mnc|City|State|ProvinceState|Country|CountryCode|CountryName|Sub-?[Ll]ocation|WorldRegion|shotLocation|dctermsLocation|[Ll]ocation(?:Created|Shown|Name|Id)?)';
const NAMED = new RegExp(`:${NAMES}(?![\\w.-])`, 'g');
const STARTED = new RegExp(`:${NAMES}`, 'g');
const PREFIXED = new RegExp(`^[\\w.-]{1,40}:${NAMES}$`);
export const isPlaceName = (name) => (name.includes(':') ? PREFIXED : /^(?:gps\w{0,40}|(?:geo)?location|latitude|longitude|city|country)$/i).test(name);

const isWord = (code) => (code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || code === 45 || code === 46 || code === 95;
const isSpace = (text, at) => {
  const code = text.charCodeAt(at);
  return code === 32 || (code >= 9 && code <= 13);
};
const afterSpace = (text, at) => {
  while (isSpace(text, at)) at++;
  return at;
};

/** Each name of a place with its prefix, such as `exif:GPSLatitude`: where it starts and ends. */
function* namesIn(text) {
  for (const m of text.matchAll(NAMED)) {
    let from = m.index;
    while (from > 0 && m.index - from < 40 && isWord(text.charCodeAt(from - 1))) from--;
    if (from < m.index) yield { from, end: m.index + m[0].length };
  }
}

/** Whether there is more than tags and space between two places. */
function hasText(text, from, end) {
  for (let at = from; at < end; ) {
    if (text[at] === '<') {
      const close = text.indexOf('>', at);
      if (close < 0 || close >= end) return true;
      at = close + 1;
    } else if (isSpace(text, at)) at++;
    else return true;
  }
  return false;
}

/** Overwrite the places in XMP, which may stand anywhere in `bytes`. @returns {boolean} whether there were any */
export function placesInText(bytes) {
  const text = latin(bytes);
  let found = false;
  const blank = (from, to) => {
    found = true;
    bytes.fill(0x20, from, to);
  };
  // Up to where the text is read: nothing is looked at twice.
  let done = 0;
  for (const { from, end } of namesIn(text)) {
    if (from < done || !isSpace(text, from - 1)) continue;
    const is = afterSpace(text, end);
    if (text[is] !== '=') continue;
    const open = afterSpace(text, is + 1);
    if (text[open] !== '"' && text[open] !== "'") continue;
    const close = text.indexOf(text[open], open + 1);
    need(close >= 0);
    done = close + 1;
    if (text.slice(open + 1, close).trim()) blank(from, done);
  }
  done = 0;
  for (const { from, end } of namesIn(text)) {
    if (from < done || text[from - 1] !== '<') continue;
    const open = text.indexOf('>', end);
    need(open >= 0);
    done = open + 1;
    if (text[open - 1] === '/') continue;
    const name = `</${text.slice(from, end)}`;
    let close = open;
    do close = text.indexOf(name, close + 1);
    while (close >= 0 && isWord(text.charCodeAt(close + name.length)));
    need(close >= 0);
    done = text.indexOf('>', close) + 1;
    need(done > 0);
    if (hasText(text, open + 1, close)) blank(from - 1, done);
  }
  return found;
}

/** A row such as `latitude: 48.1`, and the places that films have. */
const SAID = /(?:latitude|longitude)["'\\]{0,3}\s{0,9}[:=]\s{0,9}["'\\]{0,3}[+-]?\d|©xyz[^]{4}[+-]\d|loci\0{4}|location\.ISO6709/i;
/** Whether text tells a place in another way than XMP: as JSON or CBOR, which Content Credentials have, or in a row. */
export function tellsPlace(text) {
  if (SAID.test(text)) return true;
  for (const { from, end } of namesIn(text)) {
    const before = text[from - 1];
    // "exif:GPSLatitude":"48,8.25N", also within a string: \"exif:GPSLatitude\":
    if (before === '"' || before === "'") {
      let at = text[end] === '\\' ? end + 1 : end;
      if (text[at] !== before) continue;
      at = afterSpace(text, at + 1);
      if (text[at] === ':' && !/^\s{0,9}(?:""|''|\\"\\"|null|\{\}|\[\])/.test(text.slice(at + 1, at + 16))) return true;
    }
  }
  return namesInCbor(text);
}

/** Whether CBOR has the name of a place: its length comes first, with no sign of where it ends. A short length, or that of the next text, reads as a letter. */
function namesInCbor(text) {
  for (const { index: colon } of text.matchAll(STARTED)) {
    const least = Math.max(0, colon - 40);
    let from = colon;
    while (from > least && isWord(text.charCodeAt(from - 1))) from--;
    const isName = (at, size) => at < colon && at + size > colon && isPlaceName(text.slice(at, at + size));
    if (text[from - 2] === 'x' && isName(from, text.charCodeAt(from - 1))) return true;
    // A name in XMP, or in quotes.
    if (from > least && /[\s</"']/.test(text[from - 1])) continue;
    for (let at = from; at < colon; at++) {
      const size = text.charCodeAt(at) - 0x60;
      if (size > 0 && size < 24 && isName(at + 1, size)) return true;
    }
  }
  return false;
}
