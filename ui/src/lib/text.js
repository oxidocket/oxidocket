// SPDX-License-Identifier: MPL-2.0

// Text hygiene for user-written strings shown in the UI.

// Bidi embedding/override/isolate controls can make "pay folder" read as
// something else ("Trojan Source"). Ordinary RTL letters are untouched.
const BIDI_CONTROLS = /[‪-‮⁦-⁩]/g;

/** Remove invisible bidi controls from user text. Non-strings pass through. */
export const stripBidi = (s) => (typeof s === 'string' ? s.replace(BIDI_CONTROLS, '') : s);

/** "a", "a and b", "a, b and 3 more". @param {string[]} names */
export function inWords(names, most = 3) {
  const shown = names.length > most ? [...names.slice(0, most - 1), `${names.length - most + 1} more`] : names;
  return [shown.slice(0, -1).join(', '), shown.at(-1)].filter(Boolean).join(' and ');
}
