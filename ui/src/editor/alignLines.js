// SPDX-License-Identifier: MPL-2.0

// Which line of a text is which line of an earlier version of it.

const MAX_CELLS = 4_000_000;

/**
 * For each line of `now`, the index of the line of `old` it is, or -1; the
 * indexes only go up. Exact for changes of up to a few thousand lines, and
 * first come, first served beyond that.
 * @param {string[]} old
 * @param {string[]} now
 * @param {(from: number, to: number) => (string|null)[]} [spellings] other
 *   texts that the old lines `from`..`to` are the same as
 * @returns {Int32Array}
 */
export function alignLines(old, now, spellings = (from, to) => Array(to - from).fill(null)) {
  const from = new Int32Array(now.length).fill(-1);
  let start = 0;
  while (start < old.length && start < now.length && old[start] === now[start]) from[start] = start++;
  let oldEnd = old.length;
  let nowEnd = now.length;
  while (oldEnd > start && nowEnd > start && old[oldEnd - 1] === now[nowEnd - 1]) from[--nowEnd] = --oldEnd;
  const rows = oldEnd - start;
  const cols = nowEnd - start;
  if (!rows || !cols) return from;

  const spelled = spellings(start, oldEnd);
  if (rows * cols > MAX_CELLS) {
    const places = new Map();
    const add = (text, i) => (places.get(text) ?? places.set(text, []).get(text)).push(i);
    for (let i = 0; i < rows; i++) {
      add(old[start + i], i);
      if (spelled[i] !== null && spelled[i] !== old[start + i]) add(spelled[i], i);
    }
    const used = new Map();
    let last = -1;
    for (let j = 0; j < cols; j++) {
      const text = now[start + j];
      const list = places.get(text);
      if (!list) continue;
      let k = used.get(text) ?? 0;
      while (k < list.length && list[k] <= last) k++;
      used.set(text, k);
      // Not across a large part of the text, which would leave nothing for the lines after it.
      if (k < list.length && list[k] - last < 1000) from[start + j] = start + (last = list[k]);
    }
    return from;
  }

  const same = (i, j) => old[start + i] === now[start + j] || spelled[i] === now[start + j];
  // Longest common subsequence of the lines in between.
  const width = cols + 1;
  const length = new Uint32Array((rows + 1) * width);
  for (let i = rows - 1; i >= 0; i--) {
    for (let j = cols - 1; j >= 0; j--) {
      length[i * width + j] = same(i, j) ? length[(i + 1) * width + j + 1] + 1 : Math.max(length[(i + 1) * width + j], length[i * width + j + 1]);
    }
  }
  for (let i = 0, j = 0; i < rows && j < cols; ) {
    if (same(i, j)) from[start + j++] = start + i++;
    else if (length[(i + 1) * width + j] >= length[i * width + j + 1]) i++;
    else j++;
  }
  return from;
}

/**
 * The same, with a changed line taken for the old line in its place, if there
 * is one between the lines around it that stayed.
 */
export function traceLines(old, now, spellings) {
  const from = alignLines(old, now, spellings);
  let next = old.length;
  const until = Array(now.length);
  for (let j = now.length - 1; j >= 0; j--) {
    until[j] = next;
    if (from[j] >= 0) next = from[j];
  }
  let last = -1;
  for (let j = 0; j < now.length; j++) {
    if (from[j] < 0 && last + 1 < until[j]) from[j] = last + 1;
    if (from[j] >= 0) last = from[j];
  }
  return from;
}
