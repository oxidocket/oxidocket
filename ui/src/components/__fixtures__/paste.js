// SPDX-License-Identifier: MPL-2.0

/** Write into an editor's surface, as a paste: it hands the text over only after a pause. */
export function paste(surface, words) {
  surface.focus();
  const data = new Event('paste', { bubbles: true, cancelable: true });
  data.clipboardData = { getData: (type) => (type === 'text/plain' ? words : ''), files: [], types: ['text/plain'] };
  surface.dispatchEvent(data);
}
