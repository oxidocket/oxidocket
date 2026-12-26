// SPDX-License-Identifier: MPL-2.0

/** The kind of file a name suggests, as a short badge: `PDF`, `DOCX`, or `FILE`. */
export function extensionOf(name) {
  const ext = /[^.\s]\.([a-z0-9]{1,5})$/i.exec(name.trim())?.[1];
  return ext ? ext.toUpperCase() : 'FILE';
}
