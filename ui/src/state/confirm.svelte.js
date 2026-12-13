// SPDX-License-Identifier: MPL-2.0

// Ask before an action with side effects people might not expect (granting
// project access, removing someone, discarding text):
//
//   if (await confirmAction({ title, body, confirmLabel: 'Add and assign' })) …
//
// One dialog for the whole app (shell/ConfirmHost.svelte).

export const confirmState = $state({
  /** @type {null | { title: string, body: string, confirmLabel: string, cancelLabel: string, danger: boolean }} */
  request: null,
});

let settle = null;

/**
 * @param {{ title: string, body?: string, confirmLabel?: string, cancelLabel?: string, danger?: boolean }} opts
 * @returns {Promise<boolean>}
 */
export function confirmAction({ title, body = '', confirmLabel = 'Continue', cancelLabel = 'Cancel', danger = false }) {
  settle?.(false);
  confirmState.request = { title, body, confirmLabel, cancelLabel, danger };
  return new Promise((resolve) => (settle = resolve));
}

/** Called by the dialog. */
export function answerConfirm(yes) {
  confirmState.request = null;
  const s = settle;
  settle = null;
  s?.(!!yes);
}
