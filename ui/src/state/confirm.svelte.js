// SPDX-License-Identifier: MPL-2.0

// Ask before an action with side effects people might not expect (granting
// project access, removing someone, discarding text):
//
//   if (await confirmAction({ title, body, confirmLabel: 'Add and assign' })) …
//
// One dialog for the whole app (shell/ConfirmHost.svelte).

import { onForget } from '../lib/forget.js';

export const confirmState = $state({
  /** @type {null | { title: string, body: string, confirmLabel: string, cancelLabel: string, danger: boolean }} */
  request: null,
  /** @type {undefined | (() => HTMLElement | null | undefined)} Read when the dialog has closed, after `request` is gone. */
  returnFocus: undefined,
});

let settle = null;

/**
 * `returnFocus` names what gets focus afterward, when the button that led
 * here was disabled meanwhile (it lost focus, so the dialog can't know it).
 * @param {{ title: string, body?: string, confirmLabel?: string, cancelLabel?: string, danger?: boolean, returnFocus?: () => HTMLElement | null | undefined }} opts
 * @returns {Promise<boolean>}
 */
export function confirmAction({ title, body = '', confirmLabel = 'Continue', cancelLabel = 'Cancel', danger = false, returnFocus }) {
  settle?.(false);
  confirmState.request = { title, body, confirmLabel, cancelLabel, danger };
  confirmState.returnFocus = returnFocus;
  return new Promise((resolve) => (settle = resolve));
}

/** Called by the dialog. */
export function answerConfirm(yes) {
  confirmState.request = null;
  const s = settle;
  settle = null;
  s?.(!!yes);
}
// A question about a screen that is gone.
onForget(() => answerConfirm(false));
