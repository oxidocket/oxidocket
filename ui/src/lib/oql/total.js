// SPDX-License-Identifier: MPL-2.0

// "1,234 issues", "10,000+ issues": the total a search reported (see
// `total` in docs/oql.md), else what is loaded so far.

const fmt = (n) => n.toLocaleString('en-US');

/**
 * @param {{ count: number, exact: boolean } | null | undefined} total from the first page
 * @param {number} loaded rows loaded
 * @param {boolean} hasMore more pages to load
 */
export function countText(total, loaded, hasMore) {
  const [n, more] = total ? [total.count, !total.exact] : [loaded, hasMore];
  return `${fmt(n)}${more ? '+' : ''} ${n === 1 && !more ? 'issue' : 'issues'}`;
}
