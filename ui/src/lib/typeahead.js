// SPDX-License-Identifier: MPL-2.0

// Text typed while an editor is about to open (e.g. the short delay of
// click-to-edit), so it can be replayed into the editor rather than lost.

/** How many letters and digits of a Markdown text are read, not markers of a list or addresses of links. */
export const lettersIn = (text) => text.replace(/^\s*\d+[.)] |\]\([^)]*\)/gm, '').match(/[\p{L}\p{N}]/gu)?.length ?? 0;

/** The text a keydown types (a character, or "\n" for Enter), or null for anything else. */
export function typedText(e) {
  if (e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return null;
  if (e.key === 'Enter') return '\n';
  return [...e.key].length === 1 ? e.key : null;
}
