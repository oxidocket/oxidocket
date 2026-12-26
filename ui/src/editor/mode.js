// SPDX-License-Identifier: MPL-2.0

// Rich text or Markdown source: the last choice, kept in this browser.
const KEY = 'oxidocket.editorMode';

/** @returns {'rich'|'source'} */
export function rememberedMode() {
  try {
    return localStorage.getItem(KEY) === 'source' ? 'source' : 'rich';
  } catch {
    return 'rich';
  }
}

/** @param {'rich'|'source'} mode */
export function rememberMode(mode) {
  try {
    localStorage.setItem(KEY, mode);
  } catch {
    /* storage unavailable: asked again next time */
  }
}
