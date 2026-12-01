// Toast notifications. `toast.success('Token created')`, optionally with an
// action: `toast.info('Project archived', { action: { label: 'Undo', run } })`.
//
// A toast with the same tone and message as one already showing (and no
// action) isn't added again: the existing one stays up longer (`renew`).
// `claim: true` makes a message absorb the same text in any tone, so a
// global notice (maintenance) and a screen's own error for the same request
// show once.

const DURATION = 4500;
/** Toasts with a button (Undo...) stay long enough to reach it by keyboard. */
const ACTION_DURATION = 10000;
let seq = 0;

export const toasts = $state({ items: /** @type {any[]} */ ([]) });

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
