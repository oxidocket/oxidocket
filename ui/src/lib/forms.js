import { tick } from 'svelte';

/** After validation errors render, move focus to the first invalid control in `form`. */
export async function focusFirstInvalid(form) {
  await tick();
  form?.querySelector('[aria-invalid="true"]')?.focus();
}
