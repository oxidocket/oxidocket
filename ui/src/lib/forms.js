// SPDX-License-Identifier: MPL-2.0

import { tick } from 'svelte';
import { giveFocus } from './a11y.js';

/** The first invalid control in `form`; in an invalid group of radios, the chosen or first one. */
export function firstInvalid(form) {
  const el = form?.querySelector('[aria-invalid="true"]');
  return el?.getAttribute('role') === 'radiogroup' ? (el.querySelector('input:checked') ?? el.querySelector('input')) : el;
}

/** After validation errors render, move focus to the first invalid control in `form`. */
export async function focusFirstInvalid(form) {
  await tick();
  firstInvalid(form)?.focus();
}

/**
 * A button that shows it is busy is disabled, and loses focus. Call this
 * before, and the result once it is enabled again: focus goes back, unless it
 * has moved elsewhere. If it stays disabled, the button next to it gets it.
 */
export function keepFocus() {
  const had = document.activeElement;
  return async () => {
    await tick();
    if ((document.activeElement ?? document.body) !== document.body) return;
    giveFocus(had?.disabled ? had.parentElement?.querySelector('button:not(:disabled)') : had);
  };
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
