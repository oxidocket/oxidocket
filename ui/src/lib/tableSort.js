// SPDX-License-Identifier: MPL-2.0

// Sorting table rows by one column's text, as text, numbers or dates.
import { plainDigits, readDates, readNumbers } from './cellValues.js';

/** @typedef {'text'|'number'|'date'} Kind */

// Also the order of issue keys and versions: OXI-9 before OXI-12, 1.9 before 1.10.
const collator = new Intl.Collator(undefined, { sensitivity: 'base', numeric: true });

/** What stands for nothing: a dash, `n/a`, `?`. */
const NOTHING = /^(?:[\p{Pd}\u2212?…]{1,3}|n\/a|tbd|tba)$/iu;
/** So much of a column must be of a kind for the column to be. */
const MOST = 0.8;

const clean = (texts) => texts.map((text) => plainDigits(text.trim().slice(0, 500)));

const READ = {
  text: (texts) => texts,
  number: (texts) => readNumbers(texts, true).values,
  date: readDates,
};

const WORDS = {
  text: ['A to Z', 'Z to A'],
  number: ['smallest first', 'largest first'],
  date: ['oldest first', 'newest first'],
};
/** An order as people call it. @param {Kind} kind @param {'asc'|'desc'} dir */
export const orderInWords = (kind, dir) => WORDS[kind][dir === 'desc' ? 1 : 0];

/** What the values of a column are, found from all of them. @returns {Kind} */
export function kindOf(texts) {
  const said = clean(texts).filter((text) => text && !NOTHING.test(text));
  const most = (values) => values.length > 0 && values.filter((v) => v !== null).length >= MOST * values.length;
  if (most(readDates(said))) return 'date';
  const { values, fits } = readNumbers(said);
  return fits && most(values) ? 'number' : 'text';
}

/** The values of a column to compare, null for a cell that has none of this kind. @param {Kind} kind */
export function columnValues(texts, kind) {
  const said = clean(texts).map((text) => (NOTHING.test(text) ? '' : text));
  return READ[kind](said).map((value) => (value === '' ? null : value));
}

/**
 * The order of the rows whose cells in the sorted column hold `texts`: indexes
 * into `texts`. Stable. After the values, in either direction, come cells that
 * are not of the kind, and then the empty ones.
 * @param {string[]} texts
 * @param {{ dir: 'asc'|'desc', type: Kind }} by
 */
export function sortOrder(texts, { dir, type }) {
  const values = columnValues(texts, type);
  const last = texts.map((text, i) => (values[i] !== null ? 0 : text.trim() ? 1 : 2));
  const sign = dir === 'desc' ? -1 : 1;
  const compare = type === 'text' ? collator.compare : (a, b) => a - b;
  return texts.map((_, i) => i).sort((a, b) => last[a] - last[b] || (last[a] ? 0 : sign * compare(values[a], values[b])) || a - b);
}
