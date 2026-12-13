// SPDX-License-Identifier: MPL-2.0

// Markdown (API summaries, banner text, server messages) as plain words, for
// places that show text rather than render it: the palette, plan reviews.
// Code spans are kept as written (their underscores and asterisks are not
// markup), and `*`/`_` count as emphasis only at word edges, so names like
// OXIDOCKET_ALLOW_SIGNUP or snake__case survive.

/** @param {string|null|undefined} md */
export function plainText(md) {
  if (md == null || md === '') return '';
  const code = [];
  const keep = (s) => `\u0000${code.push(s) - 1}\u0000`;
  return (
    String(md)
      .replace(/`([^`]*)`/g, (_, s) => keep(s))
      .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
      .replace(/(?<!\w)(\*\*|__)(?=\S)(.+?)(?<=\S)\1(?!\w)/g, '$2')
      .replace(/(?<![\w*])([*_])(?=[^\s*_])(.+?)(?<=[^\s*_])\1(?![\w*])/g, '$2')
      .replace(/\s+/g, ' ')
      .trim()
      // eslint-disable-next-line no-control-regex
      .replace(/\u0000(\d+)\u0000/g, (_, i) => code[Number(i)])
  );
}
