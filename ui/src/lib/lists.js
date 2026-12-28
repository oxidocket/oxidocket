// SPDX-License-Identifier: MPL-2.0

// An answer and a live update can bring the same thing, in any order: a list
// takes each only once.

const idOf = (x) => x?.id ?? x;

/** `list` and one thing that was just made. A copy that is already there is no older. */
export const withNew = (list, item, { first = false } = {}) => (list.some((x) => idOf(x) === idOf(item)) ? list : first ? [item, ...list] : [...list, item]);

/** `list` and the next page of it. @param {(x: any) => any} [id] */
export function withMore(list, items, id = idOf) {
  const have = new Set(list.map(id));
  return [...list, ...items.filter((x) => !have.has(id(x)) && have.add(id(x)))];
}
