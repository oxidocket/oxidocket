// SPDX-License-Identifier: MPL-2.0

// Split pretty-printed JSON into typed runs for syntax colouring. Rendered as
// text nodes (never HTML), so response bodies can't inject markup.

const TOKEN = /("(?:[^"\\]|\\.)*")(\s*:)?|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)|\b(true|false|null)\b/g;

/** @returns {Array<{ type: 'key'|'string'|'number'|'literal'|'plain', text: string }>} */
export function tokenize(src) {
  const out = [];
  let last = 0;
  for (const m of src.matchAll(TOKEN)) {
    if (m.index > last) out.push({ type: 'plain', text: src.slice(last, m.index) });
    if (m[1]) {
      out.push({ type: m[2] ? 'key' : 'string', text: m[1] });
      if (m[2]) out.push({ type: 'plain', text: m[2] });
    } else if (m[3]) out.push({ type: 'number', text: m[3] });
    else out.push({ type: 'literal', text: m[4] });
    last = m.index + m[0].length;
  }
  if (last < src.length) out.push({ type: 'plain', text: src.slice(last) });
  return out;
}
