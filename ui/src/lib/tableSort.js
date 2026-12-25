// SPDX-License-Identifier: MPL-2.0

// Sorting table rows by one column's text, as text, numbers or dates.

const collator = new Intl.Collator(undefined, { sensitivity: 'base', numeric: true });

const READ = {
  text: (s) => s || null,
  number: (s) => {
    // `1,234.5`, `$ 12`, `45 %`: the number in it, ignoring grouping commas.
    const m = /[-+]?\d[\d,]*(?:\.\d+)?|[-+]?\.\d+/.exec(s.replace(/\u2212/g, '-'));
    return m ? Number(m[0].replaceAll(',', '')) : null;
  },
  date: (s) => {
    const t = Date.parse(s);
    return Number.isNaN(t) ? null : t;
  },
};

/**
 * The order of the rows whose cells in the sorted column hold `texts`: indexes
 * into `texts`. Stable; empty cells and those that are not of the type go last
 * either way.
 * @param {string[]} texts
 * @param {{ dir: 'asc'|'desc', type: 'text'|'number'|'date' }} by
 */
export function sortOrder(texts, { dir, type }) {
  const values = texts.map((t) => READ[type](t.trim()));
  const sign = dir === 'desc' ? -1 : 1;
  const compare = type === 'text' ? collator.compare : (a, b) => a - b;
  return texts
    .map((_, i) => i)
    .sort((a, b) => {
      if (values[a] === null || values[b] === null) return (values[a] === null) - (values[b] === null) || a - b;
      return sign * compare(values[a], values[b]) || a - b;
    });
}
