// SPDX-License-Identifier: MPL-2.0

// The basic search builder: pick values per field, get OQL. It reads back
// only OQL it can show faithfully (`fromOql` returns null otherwise, and the
// page stays in the advanced editor), so switching modes never changes what
// a query means.
import { quoteIfNeeded, tokenize } from './tokens.js';

/** Fields the builder offers, in the order they are written. */
export const BASIC_FIELDS = ['project', 'type', 'status', 'priority', 'assignee', 'label'];
export const BASIC_ORDERS = ['created', 'updated', 'priority', 'due', 'rank', 'key'];
// Markers in a field's values that no real value can equal (values never
// contain NUL): "nobody" (written `IS EMPTY`) and the function `me()`.
/** "Nobody", in a list of assignees (written `assignee IS EMPTY`). */
export const NOBODY = '\u0000nobody';
/** The function `me()` (a value `"me()"` is just text). */
export const ME = '\u0000me';

/** @typedef {{ project: string[], type: string[], status: string[], priority: string[], assignee: string[], label: string[], text: string, order: { field: string, dir: 'ASC'|'DESC' } | null }} Basic */

/** @returns {Basic} */
export function emptyBasic() {
  return { project: [], type: [], status: [], priority: [], assignee: [], label: [], text: '', order: null };
}

const value = (v) => (v === ME ? 'me()' : quoteIfNeeded(v));
const quoted = (v) => `"${v.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"`;

function clause(field, values) {
  const some = values.filter((v) => v !== NOBODY);
  const pick = some.length === 1 ? `${field} = ${value(some[0])}` : some.length ? `${field} IN (${some.map(value).join(', ')})` : '';
  if (!values.includes(NOBODY)) return pick;
  return pick ? `(${pick} OR ${field} IS EMPTY)` : `${field} IS EMPTY`;
}

/** @param {Basic} b @returns {string} */
export function toOql(b) {
  const parts = BASIC_FIELDS.filter((f) => b[f]?.length).map((f) => clause(f, b[f]));
  if (b.text.trim()) parts.push(`text ~ ${quoted(b.text.trim())}`);
  const order = b.order ? ` ORDER BY ${b.order.field} ${b.order.dir}` : '';
  return (parts.join(' AND ') + order).trim();
}

const unquote = (t) => t.text.slice(1, -1).replace(/\\(.)/g, '$1');

/** @param {string} oql @returns {Basic|null} */
export function fromOql(oql) {
  const toks = tokenize(oql).filter((t) => t.type !== 'space');
  if (toks.some((t) => t.type === 'open')) return null;
  const b = emptyBasic();
  let i = 0;
  const peek = (k = 0) => toks[i + k];
  const word = (t) => t?.text.toUpperCase();
  const take = (upper) => (word(peek()) === upper ? toks[i++] : null);

  function readValue() {
    const t = toks[i];
    if (!t) return null;
    if (t.type === 'string') return (i++, unquote(t));
    if (t.type === 'function' && t.text.toLowerCase() === 'me' && peek(1)?.text === '(' && peek(2)?.text === ')') return ((i += 3), ME);
    if (t.type === 'value' || t.type === 'number') return (i++, t.text);
    return null;
  }

  /** `field = v`, `field IN (…)` or `field IS EMPTY`: [field, values]. */
  function readClause() {
    const f = peek();
    if (f?.type !== 'field') return null;
    const field = f.text.toLowerCase();
    i++;
    const op = peek();
    if (op?.text === '=' || op?.text === '==') {
      i++;
      const v = readValue();
      return v == null ? null : [field, [v]];
    }
    if (op?.text === '~' && field === 'text') {
      i++;
      return peek()?.type === 'string' || peek()?.type === 'value' ? [field, [readValue()]] : null;
    }
    if (take('IS')) return take('EMPTY') ? [field, [NOBODY]] : null;
    if (take('IN')) {
      if (peek()?.text !== '(') return null;
      i++;
      const values = [];
      for (;;) {
        const v = readValue();
        if (v == null) return null;
        values.push(v);
        if (peek()?.type === 'comma') i++;
        else if (peek()?.text === ')') return (i++, [field, values]);
        else return null;
      }
    }
    return null;
  }

  function readTerm() {
    if (peek()?.text !== '(') return readClause();
    // `(field … OR field IS EMPTY)`
    i++;
    const a = readClause();
    if (!a || !take('OR')) return null;
    const c = readClause();
    if (!c || c[0] !== a[0] || c[1].join() !== NOBODY || peek()?.text !== ')') return null;
    i++;
    return [a[0], [...a[1], NOBODY]];
  }

  while (i < toks.length && word(peek()) !== 'ORDER') {
    if (i > 0 && !take('AND')) return null;
    const term = readTerm();
    if (!term) return null;
    const [field, values] = term;
    if (field === 'text') {
      if (b.text) return null;
      b.text = values[0];
    } else if (BASIC_FIELDS.includes(field) && !b[field].length) b[field] = values;
    else return null;
  }
  if (take('ORDER')) {
    if (!take('BY')) return null;
    const f = toks[i++];
    if (f?.type !== 'field' || !BASIC_ORDERS.includes(f.text.toLowerCase())) return null;
    const dir = take('DESC') ? 'DESC' : (take('ASC'), 'ASC');
    b.order = { field: f.text.toLowerCase(), dir };
  }
  return i === toks.length ? b : null;
}
