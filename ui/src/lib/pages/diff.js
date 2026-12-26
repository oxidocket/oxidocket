// SPDX-License-Identifier: MPL-2.0

// What changed between two versions of a page: by line, and by word inside a
// line that changed a little. Myers' algorithm, giving up on finding the
// shortest answer when two texts have next to nothing in common.

/**
 * @typedef {{ type: 'same'|'add'|'del', text: string }} Part
 * @typedef {{ type: 'same'|'add'|'del'|'change', text: string, parts?: Part[] }} DiffRow `text`: the new line of a changed one
 */

const MAX_EDITS = 1000;
const MAX_WORD_EDITS = 200;
/** Two lines are one that changed if at least this share of them stayed. */
const ALIKE = 0.4;

/** The steps from `a` to `b`. @returns {{ type: 'same'|'add'|'del', value: string }[]} */
function edits(a, b, max) {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const of = (type, list) => list.map((value) => ({ type, value }));
  return [...of('same', a.slice(0, start)), ...middle(a.slice(start, a.length - end), b.slice(start, b.length - end), max), ...of('same', a.slice(a.length - end))];
}

function middle(a, b, max) {
  const all = () => [...a.map((value) => ({ type: 'del', value })), ...b.map((value) => ({ type: 'add', value }))];
  if (!a.length || !b.length) return all();
  const limit = Math.min(max, a.length + b.length);
  const at = new Int32Array(2 * limit + 3);
  const mid = limit + 1;
  const trail = [];
  for (let d = 0; d <= limit; d++) {
    trail.push(at.slice(mid - d - 1, mid + d + 2));
    for (let k = -d; k <= d; k += 2) {
      let x = k === -d || (k !== d && at[mid + k - 1] < at[mid + k + 1]) ? at[mid + k + 1] : at[mid + k - 1] + 1;
      while (x < a.length && x - k < b.length && a[x] === b[x - k]) x++;
      at[mid + k] = x;
      if (x >= a.length && x - k >= b.length) return walkBack(a, b, trail);
    }
  }
  return all();
}

function walkBack(a, b, trail) {
  const out = [];
  let x = a.length;
  let y = b.length;
  for (let d = trail.length - 1; d >= 0; d--) {
    const at = (k) => trail[d][k + d + 1];
    const k = x - y;
    const down = k === -d || (k !== d && at(k - 1) < at(k + 1));
    const fromX = d === 0 ? 0 : at(down ? k + 1 : k - 1);
    const fromY = d === 0 ? 0 : fromX - (down ? k + 1 : k - 1);
    while (x > fromX && y > fromY) out.push({ type: 'same', value: a[(y--, --x)] });
    if (d > 0) out.push(down ? { type: 'add', value: b[--y] } : { type: 'del', value: a[--x] });
  }
  return out.reverse();
}

const words = (line) => line.match(/[\p{L}\p{N}\p{M}_]+|\s+|[^\p{L}\p{N}\p{M}_\s]/gu) ?? [];

/** The words that changed between two lines, or null if they are not alike. @returns {Part[] | null} */
function diffWords(a, b) {
  const steps = edits(words(a), words(b), MAX_WORD_EDITS);
  const stayed = steps.reduce((n, s) => n + (s.type === 'same' && s.value.trim() ? s.value.length : 0), 0);
  if (stayed < ALIKE * Math.min(a.length, b.length) || !stayed) return null;
  // Within a stretch of changes, first what went, then what came.
  const parts = [];
  let run = { del: '', add: '' };
  const push = (type, text) => {
    if (!text) return;
    if (parts.at(-1)?.type === type) parts.at(-1).text += text;
    else parts.push({ type, text });
  };
  const settle = () => {
    push('del', run.del);
    push('add', run.add);
    run = { del: '', add: '' };
  };
  for (const { type, value } of steps) {
    if (type !== 'same') run[type] += value;
    else {
      settle();
      push('same', value);
    }
  }
  settle();
  return parts;
}

const linesOf = (text) => (text ? text.replace(/\r\n?/g, '\n').split('\n') : []);

/** @param {string} from @param {string} to @returns {DiffRow[]} */
export function diffText(from, to) {
  const rows = [];
  let del = [];
  let add = [];
  const settle = () => {
    // A line that went and the one that came in its place are one changed line.
    const pairs = Math.min(del.length, add.length);
    for (let i = 0; i < pairs; i++) {
      const parts = diffWords(del[i], add[i]);
      if (parts) rows.push({ type: 'change', text: add[i], parts });
      else rows.push({ type: 'del', text: del[i] }, { type: 'add', text: add[i] });
    }
    rows.push(...del.slice(pairs).map((text) => ({ type: 'del', text })), ...add.slice(pairs).map((text) => ({ type: 'add', text })));
    del = [];
    add = [];
  };
  for (const { type, value } of edits(linesOf(from), linesOf(to), MAX_EDITS)) {
    if (type === 'del') del.push(value);
    else if (type === 'add') add.push(value);
    else {
      settle();
      rows.push({ type: 'same', text: value });
    }
  }
  settle();
  return rows;
}

/** Rows in stretches; long unchanged ones are `folded`, except `around` lines beside each change. */
export function sections(rows, around = 3) {
  const near = new Uint8Array(rows.length);
  rows.forEach((r, i) => r.type !== 'same' && near.fill(1, Math.max(0, i - around), i + around + 1));
  const out = [];
  rows.forEach((r, i) => {
    const folded = !near[i];
    if (out.at(-1)?.folded === folded) out.at(-1).rows.push(r);
    else out.push({ folded, rows: [r] });
  });
  // Folding one or two lines hides as much as it saves.
  const kept = [];
  for (const s of out) {
    if (s.folded && s.rows.length <= 2) s.folded = false;
    if (kept.length && kept.at(-1).folded === s.folded) kept.at(-1).rows.push(...s.rows);
    else kept.push(s);
  }
  return kept;
}

/** "2 lines changed, 1 line added" */
export function summary(rows) {
  const count = (type) => rows.filter((r) => r.type === type).length;
  const said = [
    [count('change'), 'changed'],
    [count('add'), 'added'],
    [count('del'), 'removed'],
  ].filter(([n]) => n);
  return said.length ? said.map(([n, what]) => `${n} ${n === 1 ? 'line' : 'lines'} ${what}`).join(', ') : 'No changes to the text';
}
