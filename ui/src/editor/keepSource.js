// SPDX-License-Identifier: MPL-2.0

// Milkdown keeps the exact text of the blocks an edit did not touch, but
// writes a touched block anew, loses what no block shows (link definitions
// that nothing uses) and only knows `\n`. These bring back what nobody meant
// to change. They work on lines.
import { alignLines, traceLines } from './alignLines.js';

/** The text with `\n` only, as everything in the editor has it. */
export const plainEnds = (text) => (text.includes('\r') ? text.replace(/\r\n?/g, '\n') : text);

/**
 * `written` with each line that only differs from a line of `source` in how it
 * is spelled replaced by that line: change one cell of a hand-aligned table,
 * and the other rows stay aligned.
 * @param {string} source the text before the edits
 * @param {string} written the text after them, touched blocks spelled anew
 * @param {(from: number, to: number) => (string|null)[]} spellings how the
 *   serializer writes the source lines `from`..`to` when nothing changed
 */
export function keepLines(source, written, spellings) {
  const old = source.split('\n');
  const now = written.split('\n');
  const from = alignLines(old, now, spellings);
  return now.map((line, j) => (from[j] < 0 ? line : old[from[j]])).join('\n');
}

const sameDefinition = (d) => JSON.stringify([d.identifier, d.url, d.title]);

/**
 * `text` with the link definitions of `source` that it lost, each before the
 * block it stood before, or at the end.
 * @param {string} source
 * @param {string} text
 * @param {(text: string) => Array<{ identifier: string, url: string, title: string|null, line: number, markdown: string }>} definitionsOf
 */
export function keepDefinitions(source, text, definitionsOf) {
  const before = definitionsOf(source);
  if (!before.length) return text;
  const left = new Map();
  for (const d of definitionsOf(text)) left.set(sameDefinition(d), (left.get(sameDefinition(d)) ?? 0) + 1);
  const lost = before.filter((d) => {
    const n = left.get(sameDefinition(d)) ?? 0;
    left.set(sameDefinition(d), n - 1);
    return n < 1;
  });
  if (!lost.length) return text;

  const now = text.split('\n');
  // Which line of the source each line was, the definitions aside.
  const gone = new Set(lost.flatMap((d) => d.markdown.split('\n').map((_, i) => d.line + i)));
  const kept = [];
  const at = [];
  source.split('\n').forEach((line, i) => gone.has(i) || (kept.push(line), at.push(i)));
  const from = traceLines(kept, now);
  const insert = Array.from({ length: now.length + 1 }, () => []);
  for (const d of lost) {
    let j = now.findIndex((line, j) => at[from[j]] > d.line && line.trim() && (j === 0 || !now[j - 1].trim()));
    // Never in the middle of an indented or nested block.
    if (j < 0 || /^[ \t]/.test(now[j])) j = now.length;
    insert[j].push(d.markdown);
  }
  const out = [];
  now.forEach((line, j) => {
    if (insert[j].length) out.push(...insert[j], '');
    out.push(line);
  });
  const last = insert[now.length];
  if (last.length) {
    let blanks = 0;
    while (out.length && !out[out.length - 1].trim()) {
      out.pop();
      blanks++;
    }
    if (out.length) out.push('');
    out.push(...last, ...Array(blanks).fill(''));
  }
  return out.join('\n');
}

const ENDS = /\r\n|\r|\n/g;

/** `text` (with `\n` only) with the line ends of `source`: each line its own, a new line those around it. */
export function keepEnds(source, text) {
  if (!source.includes('\r')) return text;
  const ends = source.match(ENDS);
  const now = text.split('\n');
  const from = traceLines(source.split(ENDS), now);
  let end = ends[0];
  return now.map((line, j) => (j === now.length - 1 ? line : line + (end = (from[j] >= 0 && ends[from[j]]) || end))).join('');
}
