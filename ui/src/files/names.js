// SPDX-License-Identifier: MPL-2.0

/** The numbers in use for each name on the screen. @type {Map<string, Set<number>>} */
const taken = new Map();

/**
 * A name that no other viewer on the screen has: the same file can be there
 * several times, and a list of regions would show them all alike.
 * @returns {{ name: string, release: () => void }}
 */
export function nameApart(label) {
  const numbers = taken.get(label) ?? new Set();
  taken.set(label, numbers);
  let number = 1;
  while (numbers.has(number)) number++;
  numbers.add(number);
  return {
    name: number === 1 ? label : `${label} (${number})`,
    release() {
      numbers.delete(number);
      if (!numbers.size) taken.delete(label);
    },
  };
}
