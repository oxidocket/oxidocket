// SPDX-License-Identifier: MPL-2.0

// The files of a public text, for people who are not signed on: texts name them by
// the address for members, and visitors have one of their own.
import { BASE } from '../lib/api.js';
import { fileInHref } from '../lib/references.js';

const PUBLIC = `${BASE}/public/attachments/`;
export const previewPath = (id) => `/public/attachments/${id}/preview`;
export const publicContentUrl = (id) => `${PUBLIC}${id}/content`;
/** The file a public address names, or null. */
export const publicFileIn = (address) => (address?.startsWith(PUBLIC) ? address.slice(PUBLIC.length).split('/')[0] : null);

/**
 * What stands in place of the address of a file, for `renderMarkdown`: the public
 * one, or null (no link) if visitors do not get the file.
 * @param {Array<{ id: string, available: boolean }>} files what the answer says of them
 */
export function publicAddress(files) {
  const hidden = new Set(files.filter((f) => !f.available).map((f) => f.id));
  return (address) => {
    const id = fileInHref(address);
    return !id ? address : hidden.has(id) ? null : publicContentUrl(id);
  };
}
