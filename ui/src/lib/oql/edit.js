// SPDX-License-Identifier: MPL-2.0

// Editing an OQL query: accepting a suggestion, applying a "did you mean"
// fix. Pure; positions from the server are characters (see offsets.js),
// returned cursors are UTF-16 indices for the textarea.
import { spanOf, toUtf16 } from './offsets.js';
import { quoteIfNeeded } from './tokens.js';

/**
 * An edit: the resulting text and cursor, and the same as "replace
 * `start..end` (UTF-16) with `insert`", which the editor applies as one
 * undoable insertion.
 * @typedef {{ text: string, cursor: number, start: number, end: number, insert: string }} Edit
 */

/**
 * Insert `suggestion` where `/search/suggest` said (`result.replace`) and put
 * the cursor after it, ready for what comes next.
 * @param {string} text the text the suggestions were computed for
 * @param {{ replace: { start: number, end: number } }} result
 * @param {{ insert: string, kind: string }} suggestion
 * @returns {Edit}
 */
export function applySuggestion(text, result, suggestion) {
  const start = toUtf16(text, result.replace.start);
  const end = toUtf16(text, result.replace.end);
  const after = text.slice(end);
  const list = suggestion.kind === 'operator' && /^(NOT\s+)?IN$/i.test(suggestion.insert);
  const suffix = /^[\s),]/.test(after) || (list && after.startsWith('(')) ? '' : list ? ' (' : ' ';
  const inserted = suggestion.insert + suffix;
  return { text: text.slice(0, start) + inserted + after, cursor: start + inserted.length, start, end, insert: inserted };
}

/** The correction offered by an error's hint ("did you mean `status`?"), or null. */
export function didYouMean(error) {
  const m = /did you mean `([^`]+)`\?/.exec(error?.hint ?? '');
  return m ? m[1] : null;
}

/** Apply an error's "did you mean" correction to its exact span, or null if it has none. @returns {Edit|null} */
export function applyFix(text, error) {
  const fix = didYouMean(error);
  if (fix == null) return null;
  const [start, end] = spanOf(text, error);
  const quoted = /^["']/.test(text.slice(start, end));
  const replacement = quoted ? `"${fix.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"` : quoteIfNeeded(fix);
  return { text: text.slice(0, start) + replacement + text.slice(end), cursor: start + replacement.length, start, end, insert: replacement };
}

/**
 * `error` and `oqlError` props for an OqlEditor from a failed save (an
 * ApiError, or null), for the field `field` of the request.
 */
export function oqlFieldProps(e, field) {
  return { error: e?.fieldErrors?.[field], oqlError: e?.problem?.oql_error ?? null };
}
