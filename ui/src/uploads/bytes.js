// SPDX-License-Identifier: MPL-2.0

const decoder = new TextDecoder('latin1');
/** Bytes as text with one character for each, at the same place. @param {Uint8Array} bytes */
export const latin = (bytes) => decoder.decode(bytes);
export const viewOf = (bytes) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

/** One array from many. @param {Uint8Array[]} parts */
export function joined(parts) {
  const all = new Uint8Array(parts.reduce((sum, p) => sum + p.length, 0));
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.length;
  }
  return all;
}

/** The data of a photo is not as its kind says, or in a way that is not known here. */
export class Unreadable extends Error {}
export const need = (fine) => {
  if (!fine) throw new Unreadable('The data of this photo cannot be read.');
};
