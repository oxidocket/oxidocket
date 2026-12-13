// SPDX-License-Identifier: MPL-2.0

import { tick } from 'svelte';

/** After validation errors render, move focus to the first invalid control in `form`. */
export async function focusFirstInvalid(form) {
  await tick();
  form?.querySelector('[aria-invalid="true"]')?.focus();
}

/**
 * Attachment: ⌘/Ctrl+Enter submits the form from any of its fields, including
 * multi-line ones. Usage: `<form {@attach submitOnModEnter}>`.
 * @param {HTMLFormElement} form
 */
export function submitOnModEnter(form) {
  const onKey = (e) => {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      form.requestSubmit();
    }
  };
  form.addEventListener('keydown', onKey);
  return () => form.removeEventListener('keydown', onKey);
}
