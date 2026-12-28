// SPDX-License-Identifier: MPL-2.0

/** A name as the server keeps it (attachments/name.rs): without characters that nobody sees, such as those that turn the direction of text around. The two joiners are needed to write some languages and emoji. Titles have a rule of their own, there as here (`cleanTitle` in text.js). */
export const visibleName = (name) => name.replace(/(?![\u200c\u200d])[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Co}]/gu, '').trim();

/** The kind of file a name suggests, as a short badge: `PDF`, `DOCX`, or `FILE`. */
export function extensionOf(name) {
  const ext = /[^.\s]\.([a-z0-9]{1,5})$/i.exec(name.trim())?.[1];
  return ext ? ext.toUpperCase() : 'FILE';
}
