// SPDX-License-Identifier: MPL-2.0

// Text hygiene for user-written strings shown in the UI.

// Bidi embedding/override/isolate controls can make "pay folder" read as
// something else ("Trojan Source"). Ordinary RTL letters are untouched.
const BIDI_CONTROLS = /[‪-‮⁦-⁩]/g;

/** Remove invisible bidi controls from user text. Non-strings pass through. */
export const stripBidi = (s) => (typeof s === 'string' ? s.replace(BIDI_CONTROLS, '') : s);

// Titles are short and stand among other words, so more goes: soft hyphens,
// zero-width spaces, directional marks, byte order marks and tags. The joiners
// stay: some languages and emoji need them.
const HIDDEN = /[\u00AD\u061C\u180E\u200B\u200E\u200F\u202A-\u202E\u2060-\u206F\uFEFF\uFFF9-\uFFFB\u{E0000}-\u{E007F}]/gu;
/** Spaces, and letters and marks that look like one or like nothing. */
const BLANK = /^(?:[\s\u034F\u115F\u1160\u17B4\u17B5\u180B-\u180F\u200C\u200D\u2800\u3164\uFFA0]|[\uFE00-\uFE0F]|[\u{E0100}-\u{E01EF}])*$/u;

/** The title of a page or an issue as the server keeps it (`clean_title` in work/mod.rs); empty when there is nothing to see. */
export function cleanTitle(title) {
  const shown = title.replace(HIDDEN, '');
  return BLANK.test(shown) ? '' : shown.trim();
}
