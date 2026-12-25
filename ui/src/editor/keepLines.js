// SPDX-License-Identifier: MPL-2.0

// Milkdown keeps the exact text of the blocks an edit did not touch, but
// writes a touched block anew: change one cell and every row of a hand-aligned
// table is respaced. Here the lines of such a block that say the same as before
// get their old spelling back.

const MAX_CELLS = 4_000_000;

/**
 * `written` with each line that only differs from a line of `source` in how it
 * is spelled replaced by that line.
 * @param {string} source the text before the edits
 * @param {string} written the text after them, touched blocks spelled anew
 * @param {(from: number, to: number) => (string|null)[]} spellings how the
 *   serializer writes the source lines `from`..`to` when nothing changed
 */
export function keepLines(source, written, spellings) {
  const old = source.split('\n');
  const now = written.split('\n');
  let start = 0;
  while (start < old.length && start < now.length && old[start] === now[start]) start++;
  let oldEnd = old.length;
  let nowEnd = now.length;
  while (oldEnd > start && nowEnd > start && old[oldEnd - 1] === now[nowEnd - 1]) {
    oldEnd--;
    nowEnd--;
  }
  const rows = oldEnd - start;
  const cols = nowEnd - start;
  if (!rows || !cols || rows * cols > MAX_CELLS) return written;

  const spelled = spellings(start, oldEnd);
  const same = (i, j) => old[start + i] === now[start + j] || spelled[i] === now[start + j];
  // Longest common subsequence of the lines in between.
  const width = cols + 1;
  const length = new Uint32Array((rows + 1) * width);
  for (let i = rows - 1; i >= 0; i--) {
    for (let j = cols - 1; j >= 0; j--) {
      length[i * width + j] = same(i, j) ? length[(i + 1) * width + j + 1] + 1 : Math.max(length[(i + 1) * width + j], length[i * width + j + 1]);
    }
  }
  const out = now.slice(0, start);
  let i = 0;
  let j = 0;
  while (j < cols) {
    if (i < rows && same(i, j)) out.push(old[start + i++]), j++;
    else if (i < rows && length[(i + 1) * width + j] >= length[i * width + j + 1]) i++;
    else out.push(now[start + j++]);
  }
  return out.concat(now.slice(nowEnd)).join('\n');
}
