// SPDX-License-Identifier: MPL-2.0

/**
 * Split one line into its prose and its code spans (a run of backticks up to
 * the next run of the same length), in order. In linear time.
 * @returns {Array<{ text: string, code: boolean }>}
 */
export function codeSpans(line) {
  if (!line.includes('`')) return [{ text: line, code: false }];
  const runs = [...line.matchAll(/`+/g)].map((m) => ({ at: m.index, size: m[0].length }));
  // For each run, the next one of the same length.
  const next = Array(runs.length);
  const seen = new Map();
  for (let i = runs.length - 1; i >= 0; i--) {
    next[i] = seen.get(runs[i].size);
    seen.set(runs[i].size, i);
  }
  const out = [];
  let from = 0;
  for (let i = 0; i < runs.length; i++) {
    const close = next[i];
    if (close === undefined) continue;
    const { at } = runs[i];
    const end = runs[close].at + runs[close].size;
    if (at > from) out.push({ text: line.slice(from, at), code: false });
    out.push({ text: line.slice(at, end), code: true });
    from = end;
    i = close;
  }
  if (from < line.length) out.push({ text: line.slice(from), code: false });
  return out;
}
