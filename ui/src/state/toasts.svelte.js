// SPDX-License-Identifier: MPL-2.0

// Toast notifications. `toast.success('Token created')`, optionally with an
// action: `toast.info('Project archived', { action: { label: 'Undo', run } })`.
//
// A toast with the same tone and message as one already showing (and no
// action) isn't added again: the existing one stays up longer (`renew`).
// `claim: true` makes a message absorb the same text in any tone, so a
// global notice (maintenance) and a screen's own error for the same request
// show once.

import { onForget } from '../lib/forget.js';

const DURATION = 4500;
/** Toasts with a button (Undo...) stay long enough to reach it by keyboard. */
const ACTION_DURATION = 10000;
let seq = 0;

export const toasts = $state({ items: /** @type {any[]} */ ([]) });

onForget(() => {
  toasts.items = [];
});

function push(tone, message, { action, duration = action ? ACTION_DURATION : tone === 'error' ? 8000 : DURATION, claim = false } = {}) {
  if (!action) {
    const same = toasts.items.find((t) => !t.action && t.message === message && (t.tone === tone || t.claim));
    if (same) {
      same.renew += 1;
      return same.id;
    }
  }
  const id = ++seq;
  toasts.items.push({ id, tone, message, action, duration, claim, renew: 0 });
  if (toasts.items.length > 4) toasts.items.shift();
  return id;
}

export function dismiss(id) {
  const i = toasts.items.findIndex((t) => t.id === id);
  if (i >= 0) toasts.items.splice(i, 1);
}

export const toast = {
  success: (m, o) => push('success', m, o),
  error: (m, o) => push('error', m, o),
  info: (m, o) => push('info', m, o),
};

/**
 * The one confirmation for a successful save (docs/ARCHITECTURE.md, "Saving"):
 * a success toast saying what changed, with Undo when it can be reverted.
 * Undo lives only in this toast, never inline as well.
 *
 *   saved('Profile')                                  -> "Profile saved"
 *   saved('Mia', { verb: 'deactivated', undo })       -> "Mia deactivated" [Undo]
 *   saved('Password', { verb: 'changed', detail })    -> "Password changed. <detail>"
 *
 * `undo` may be async; if it fails, an error toast says why.
 * @param {string} what
 * @param {{ verb?: string, detail?: string, undo?: () => unknown }} [opts]
 * @returns {number} the toast id
 */
export function saved(what, { verb = 'saved', detail = '', undo } = {}) {
  const message = detail ? `${what} ${verb}. ${detail}` : `${what} ${verb}`;
  if (!undo) return toast.success(message);
  const run = async () => {
    try {
      await undo();
    } catch (e) {
      toast.error(`Couldn't undo: ${e?.message ?? 'please try again.'}`);
    }
  };
  return toast.success(message, { action: { label: 'Undo', run } });
}
