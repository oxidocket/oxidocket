// SPDX-License-Identifier: MPL-2.0

// Coloured segments for the editor's backdrop: tokens split wherever a
// marked range (an error span, a warning, the caret) starts or ends.
// Positions are UTF-16 indices. Rendered as text nodes, never HTML.

/**
 * @param {Array<{ type: string, text: string, start: number, end: number }>} tokens covering the text
 * @param {Array<{ start: number, end: number, mark: string }>} ranges
 * @returns {Array<{ type: string, text: string, marks: string[] }>}
 */
export function paint(tokens, ranges) {
  const out = [];
  const empty = ranges.filter((r) => r.start === r.end);
  const spans = ranges.filter((r) => r.start < r.end);
  const gapsAt = (pos) => {
    for (const r of empty) if (r.start === pos) out.push({ type: 'gap', text: '', marks: [r.mark] });
  };
  for (const t of tokens) {
    const cuts = new Set([t.start, t.end]);
    for (const r of [...spans, ...empty]) for (const p of [r.start, r.end]) if (p > t.start && p < t.end) cuts.add(p);
    const points = [...cuts].sort((a, b) => a - b);
    for (let k = 0; k < points.length - 1; k++) {
      const [a, b] = [points[k], points[k + 1]];
      gapsAt(a);
      const marks = spans.filter((r) => r.start <= a && r.end >= b).map((r) => r.mark);
      out.push({ type: t.type, text: t.text.slice(a - t.start, b - t.start), marks });
    }
  }
  gapsAt(tokens.length ? tokens[tokens.length - 1].end : 0);
  return out;
}
