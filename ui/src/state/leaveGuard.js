// SPDX-License-Identifier: MPL-2.0

// Unsaved edits: leaving the screen (a link, a tab, the palette) asks first,
// and closing or reloading the page gets the browser's own warning. Signing
// out asks too (signOut.js).
import { hasDrafts } from '../lib/drafts.js';
import { inWords } from '../lib/text.js';
import { confirmAction } from './confirm.svelte.js';
import { navigate, setLeaveGuard } from './nav.svelte.js';

const watched = new Set();
/**
 * Have signing out ask about text on the screen: `dirty` is called when it
 * matters, and brings the draft up to date. The browser asks as well, before
 * it closes or reloads the page. Returns the cleanup.
 * @param {() => boolean} dirty
 */
export function watchUnsaved(dirty) {
  const warn = (ev) => dirty() && ev.preventDefault();
  watched.add(dirty);
  addEventListener('beforeunload', warn);
  return () => (removeEventListener('beforeunload', warn), watched.delete(dirty));
}
const files = new Set();
/**
 * Files in a text that are not uploaded. A draft cannot keep them, so every
 * question about leaving names them. `names` is called when it matters.
 * Returns the cleanup.
 * @param {() => string[]} names
 */
export function watchFiles(names) {
  files.add(names);
  return () => files.delete(names);
}
const lost = (names) => (names.length ? `${inWords(names)} ${names.length === 1 ? 'is' : 'are'} not uploaded and will be gone.` : '');
/** What to say about the files that are not uploaded, or ''. */
export const lostFiles = () => lost([...files].flatMap((names) => names()));

/** Bring every draft up to date with the screen. @returns {boolean} whether the screen has anything unsaved */
export const settleDrafts = () => [...watched].filter((dirty) => dirty()).length > 0;
/** Is anything in this tab not saved, on this screen or kept from another? */
export const anythingUnsaved = () => settleDrafts() || hasDrafts();

/**
 * Cancel, where something was written. `sent`: it is being saved, and that goes on.
 * `files`: the names
 * of those that are not uploaded.
 * @param {{ title?: string, sent?: boolean, files?: string[] }} [about]
 * @returns {Promise<boolean>} whether it may go
 */
export const askDiscard = ({ title = 'Discard your changes?', sent = false, files = [] } = {}) =>
  confirmAction({
    ...(sent ? { title: 'Stop editing?', confirmLabel: 'Stop editing' } : { title, confirmLabel: 'Discard' }),
    body: `${sent ? 'What you sent is still being saved. What you wrote since then, or what can’t be saved, will be gone.' : 'What you wrote will be gone.'} ${lost(files)}`.trim(),
    cancelLabel: 'Keep editing',
    danger: true,
  });

/**
 * Guard against leaving while there are unsaved edits. Call it while the
 * screen is dirty (e.g. inside an `$effect`); it returns the cleanup.
 * @param {string} body what would be lost, e.g. "Your changes to this board are not saved yet."
 * @param {(href?: string) => boolean} [dirty] asked on the way out (to `href`, if that is known), by a screen that only knows then
 */
export function guardUnsaved(body, dirty = () => true) {
  const stop = setLeaveGuard((href) => {
    if (!dirty(href)) return true;
    confirmAction({ title: 'Leave without saving?', body: `${body} ${lostFiles()}`.trim(), confirmLabel: 'Leave', cancelLabel: 'Keep editing', danger: true }).then((yes) => yes && (stop(), navigate(href, { force: true })));
    return false;
  });
  const forget = watchUnsaved(() => dirty());
  return () => (forget(), stop());
}
