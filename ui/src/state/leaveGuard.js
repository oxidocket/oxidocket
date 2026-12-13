// SPDX-License-Identifier: MPL-2.0

// Unsaved edits: leaving the screen (a link, a tab, the palette) asks first,
// and closing or reloading the page gets the browser's own warning.
import { confirmAction } from './confirm.svelte.js';
import { navigate, setLeaveGuard } from './nav.svelte.js';

/**
 * Guard against leaving while there are unsaved edits. Call it while the
 * screen is dirty (e.g. inside an `$effect`); it returns the cleanup.
 * @param {string} body what would be lost, e.g. "Your changes to this board are not saved yet."
 */
export function guardUnsaved(body) {
  const warn = (ev) => ev.preventDefault();
  addEventListener('beforeunload', warn);
  const stop = setLeaveGuard((href) => {
    confirmAction({ title: 'Leave without saving?', body, confirmLabel: 'Leave', cancelLabel: 'Keep editing', danger: true }).then((yes) => yes && (stop(), navigate(href, { force: true })));
    return false;
  });
  return () => (removeEventListener('beforeunload', warn), stop());
}
