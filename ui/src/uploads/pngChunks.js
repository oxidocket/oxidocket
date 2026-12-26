// SPDX-License-Identifier: MPL-2.0

// What the text chunks of a PNG need: its checksum, unpacking and packing.
import { joined, need } from './bytes.js';

const TABLE = Uint32Array.from({ length: 256 }, (_, n) => {
  for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
  return n;
});
/** @param {Uint8Array} bytes the type of a chunk and its data */
export const crc32 = (bytes) => (bytes.reduce((crc, b) => TABLE[(crc ^ b) & 255] ^ (crc >>> 8), 0xffffffff) ^ 0xffffffff) >>> 0;

/** All text about a photo together is not larger. A small chunk could unpack to gigabytes. */
export const MOST = 32 * 2 ** 20;
/** @param {Uint8Array} bytes data in the zlib format @param {number} [most] */
export async function inflated(bytes, most = MOST) {
  const reader = new Response(bytes).body.pipeThrough(new DecompressionStream('deflate')).getReader();
  const parts = [];
  let size = 0;
  for (;;) {
    // What is not packed as it says ends with an error.
    const { done, value } = await reader.read().catch(() => need(false));
    if (done) return joined(parts);
    parts.push(value);
    size += value.length;
    if (size > most) reader.cancel().catch(() => {});
    need(size <= most);
  }
}
/** @param {Uint8Array} bytes */
export const deflated = async (bytes) => new Uint8Array(await new Response(new Response(bytes).body.pipeThrough(new CompressionStream('deflate'))).arrayBuffer());

/** A chunk with its length and checksum. @param {Uint8Array} type @param {Uint8Array[]} data */
export function chunkOf(type, ...data) {
  const size = data.reduce((sum, d) => sum + d.length, 0);
  const all = new Uint8Array(size + 12);
  const view = new DataView(all.buffer);
  view.setUint32(0, size);
  let at = 4;
  for (const part of [type, ...data]) {
    all.set(part, at);
    at += part.length;
  }
  view.setUint32(at, crc32(all.subarray(4, at)));
  return all;
}
