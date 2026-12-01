// Fuzzy matching for the command palette. A query matches when its characters
// appear in order in the text. Among all alignments we pick the best one with a
// small dynamic program, rewarding word starts and contiguous runs and
// penalising gaps and long candidates.

const WORD_START = 10; // first character of the text
const BOUNDARY = 8; // start of a word ("to *p*rojects", "api*T*oken")
const CONSECUTIVE = 6;
const GAP = 0.5; // per skipped character between matches
const LEADING = 0.2; // per character before the first match
const LENGTH = 0.05; // per character of candidate length

const isAlnum = (c) => /[\p{L}\p{N}]/u.test(c);

function bonusAt(text, i) {
  if (i === 0) return WORD_START;
  const prev = text[i - 1];
  const cur = text[i];
  if (!isAlnum(prev)) return BOUNDARY;
  if (prev === prev.toLowerCase() && cur !== cur.toLowerCase()) return BOUNDARY; // camelCase
  return 0;
}

/**
 * @param {string} query
 * @param {string} text
 * @returns {{ score: number, indices: number[] } | null}
 */
export function score(query, text) {
  const q = query.replace(/\s+/g, '').toLowerCase();
  if (!q) return { score: 0, indices: [] };
  const t = text.toLowerCase();
  const n = t.length;
  const m = q.length;
  if (m > n) return null;

  // best[j][i]: best score with q[j] matched at t[i]; from[j][i]: previous index.
  const best = Array.from({ length: m }, () => new Array(n).fill(-Infinity));
  const from = Array.from({ length: m }, () => new Array(n).fill(-1));
  for (let i = 0; i < n; i++) {
    if (t[i] === q[0]) best[0][i] = 1 + bonusAt(text, i) - LEADING * i;
  }
  for (let j = 1; j < m; j++) {
    for (let i = j; i < n; i++) {
      if (t[i] !== q[j]) continue;
      const bonus = 1 + bonusAt(text, i);
      for (let k = j - 1; k < i; k++) {
        const prev = best[j - 1][k];
        if (prev === -Infinity) continue;
        const s = prev + bonus + (k === i - 1 ? CONSECUTIVE : -GAP * (i - k - 1));
        if (s > best[j][i]) {
          best[j][i] = s;
          from[j][i] = k;
        }
      }
    }
  }

  let end = -1;
  for (let i = 0; i < n; i++) if (best[m - 1][i] > (end < 0 ? -Infinity : best[m - 1][end])) end = i;
  if (end < 0 || best[m - 1][end] === -Infinity) return null;

  const indices = new Array(m);
  for (let j = m - 1, i = end; j >= 0; j--) {
    indices[j] = i;
    i = from[j][i];
  }
  return { score: best[m - 1][end] - LENGTH * n, indices };
}

const SECONDARY_WEIGHT = 0.8;

/**
 * Rank items by fuzzy score. `secondary` (e.g. keywords) matches at a discount
 * and contributes no highlight indices; the better of the two scores wins, so
 * an exact keyword beats a scattered title match.
 * @template T
 * @param {string} query
 * @param {T[]} items
 * @param {(item: T) => string} primary
 * @param {(item: T) => string|undefined} [secondary]
 */
export function rank(query, items, primary, secondary) {
  const out = [];
  items.forEach((item, order) => {
    const p = score(query, primary(item));
    const extra = secondary?.(item);
    const s = extra ? score(query, extra) : null;
    const sScore = s ? s.score * SECONDARY_WEIGHT : -Infinity;
    if (p && p.score >= sScore) out.push({ item, score: p.score, indices: p.indices, order });
    else if (s) out.push({ item, score: sScore, indices: [], order });
  });
  return out.sort((a, b) => b.score - a.score || a.order - b.order);
}

/**
 * Filter a visible list: fuzzy on the primary text (names, keys), plain
 * substring on secondary text (descriptions), where fuzzy matching is noise.
 * Fuzzy hits come first, best first; substring-only hits keep input order.
 * @template T
 * @param {string} query
 * @param {T[]} items
 * @param {(item: T) => string} primary
 * @param {(item: T) => string} [secondary]
 * @returns {T[]}
 */
export function filterList(query, items, primary, secondary) {
  const q = query.trim().toLowerCase();
  if (!q) return items;
  const fuzzy = rank(q, items, primary).map((r) => r.item);
  const hit = new Set(fuzzy);
  const rest = items.filter((it) => !hit.has(it) && (secondary?.(it) ?? '').toLowerCase().includes(q));
  return [...fuzzy, ...rest];
}

/** Split text into runs for rendering highlighted matches. */
export function highlight(text, indices) {
  const set = new Set(indices);
  const runs = [];
  for (let i = 0; i < text.length; i++) {
    const match = set.has(i);
    const last = runs[runs.length - 1];
    if (last && last.match === match) last.text += text[i];
    else runs.push({ text: text[i], match });
  }
  return runs;
}
