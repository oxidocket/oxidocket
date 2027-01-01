// SPDX-License-Identifier: MPL-2.0

// Stands in for the package `decode-named-character-reference`, which the
// Markdown parser of the editor uses (vite.config.js). In a browser, that one
// assigns a string to `innerHTML`, which our CSP forbids.
import { decodeReferences } from '../lib/text.js';

/** @param {string} name without `&` and `;` @returns {string|false} */
export function decodeNamedCharacterReference(name) {
  const reference = `&${name};`;
  const character = decodeReferences(reference);
  return character !== reference && character;
}
