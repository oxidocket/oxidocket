// SPDX-License-Identifier: MPL-2.0

const MARKER = /^ {0,3}(`{3,}|~{3,})(.*)$/;

/**
 * Follows fenced code blocks through the lines of a Markdown text. Call it
 * with each line in turn: 'open' and 'close' are the fences themselves, 'code'
 * is a line inside, null is a line outside.
 * @returns {(line: string) => 'open'|'code'|'close'|null}
 */
export function fenceTracker() {
  let fence = null;
  return (line) => {
    const m = MARKER.exec(line);
    if (fence) {
      if (!m || m[1][0] !== fence[0] || m[1].length < fence.length || /[^ \t]/.test(m[2])) return 'code';
      fence = null;
      return 'close';
    }
    // The info string of a backtick fence has no backtick (else it is a code span).
    if (!m || (m[1][0] === '`' && m[2].includes('`'))) return null;
    fence = m[1];
    return 'open';
  };
}
