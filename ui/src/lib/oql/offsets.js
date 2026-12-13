// SPDX-License-Identifier: MPL-2.0

// The OQL API counts positions in characters (Unicode scalar values); the
// browser's strings and selections count UTF-16 code units. Every position
// crossing that boundary (error spans, cursor_pos, suggestion ranges) goes
// through these two helpers.

/** The server's character offset of UTF-16 index `index` in `text`. */
export function toScalar(text, index) {
  let n = 0;
  for (let i = 0; i < Math.min(index, text.length); i++) {
    const c = text.charCodeAt(i);
    // Count a surrogate pair once, on its high half.
    if (c < 0xdc00 || c > 0xdfff) n++;
  }
  return n;
}

/** The UTF-16 index of the server's character offset `offset` in `text` (clamped to the end). */
export function toUtf16(text, offset) {
  let i = 0;
  for (let n = 0; n < offset && i < text.length; n++) {
    const c = text.charCodeAt(i);
    i += c >= 0xd800 && c <= 0xdbff && i + 1 < text.length ? 2 : 1;
  }
  return i;
}

/** A server span `{position, length}` as a UTF-16 `[start, end)`. */
export function spanOf(text, { position, length }) {
  const start = toUtf16(text, position);
  return [start, toUtf16(text, position + length)];
}
