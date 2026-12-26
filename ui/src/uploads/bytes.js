// SPDX-License-Identifier: MPL-2.0

const decoder = new TextDecoder('latin1');
/** Bytes as text with one character for each, at the same place. @param {Uint8Array} bytes */
export const latin = (bytes) => decoder.decode(bytes);
export const viewOf = (bytes) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

/** Whether a TIFF file starts here. Exif is one, too. */
export const isTiff = (bytes) => /^(II\*\0|MM\0\*)/.test(latin(bytes.subarray(0, 4)));
const SIZES = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8, 4];
export function sizeOf(bytes, entry, little) {
  const view = viewOf(bytes);
  return (SIZES[view.getUint16(entry + 2, little)] ?? 1) * view.getUint32(entry + 4, little);
}
/** The value of the entry of a TIFF directory at `entry`, cut where `bytes` end. `shift`: where its places are counted from. */
export function valueOf(bytes, entry, little, shift = 0) {
  const size = sizeOf(bytes, entry, little);
  const at = size > 4 ? Math.max(0, viewOf(bytes).getUint32(entry + 8, little) + shift) : entry + 8;
  return bytes.subarray(Math.min(at, bytes.length), Math.min(at + size, bytes.length));
}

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
