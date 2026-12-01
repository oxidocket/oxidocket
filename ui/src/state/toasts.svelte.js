// Toast notifications. `toast.success('Token created')`, optionally with an
// action: `toast.info('Project archived', { action: { label: 'Undo', run } })`.

const DURATION = 4500;
let seq = 0;

export const toasts = $state({ items: /** @type {any[]} */ ([]) });

function push(tone, message, { action, duration = tone === 'error' ? 8000 : DURATION } = {}) {
  // The same message twice (e.g. a global maintenance notice and the screen's
  // own error for that request) shows once.
  const same = toasts.items.find((t) => t.message === message);
  if (same) return same.id;
  const id = ++seq;
  toasts.items.push({ id, tone, message, action, duration });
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
