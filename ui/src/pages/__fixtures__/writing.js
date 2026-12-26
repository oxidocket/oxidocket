// SPDX-License-Identifier: MPL-2.0

import { expect, vi } from 'vitest';

/** Write into the rich text of a page, as a paste: the editor hands it over only after a pause. */
export async function writeText(text) {
  const box = await vi.waitFor(() => document.querySelector('.editor[aria-label="Text of the page"]') ?? Promise.reject(new Error('no editor')), { timeout: 4000 });
  if (!box.querySelector('.ProseMirror')) box.querySelector('textarea, [tabindex]')?.focus();
  const surface = await vi.waitFor(() => box.querySelector('.rich:not([hidden]) .ProseMirror') ?? Promise.reject(new Error('not ready')), { timeout: 4000 });
  surface.focus();
  const data = new Event('paste', { bubbles: true, cancelable: true });
  data.clipboardData = { getData: (type) => (type === 'text/plain' ? text : ''), files: [], types: ['text/plain'] };
  surface.dispatchEvent(data);
  expect(surface.textContent).toContain(text.trim());
}
