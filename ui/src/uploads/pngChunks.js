// SPDX-License-Identifier: MPL-2.0

// What the text chunks of a PNG need: its checksum, and unpacking.

const TABLE = Uint32Array.from({ length: 256 }, (_, n) => {
  for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
  return n;
});
/** @param {Uint8Array} bytes the type of a chunk and its data */
export const crc32 = (bytes) => (bytes.reduce((crc, b) => TABLE[(crc ^ b) & 255] ^ (crc >>> 8), 0xffffffff) ^ 0xffffffff) >>> 0;

/** No text about a photo is larger. A small chunk could unpack to gigabytes. */
const MOST = 32 * 2 ** 20;
/** @param {Uint8Array} bytes data in the zlib format */
export async function inflated(bytes) {
  const reader = new Response(bytes).body.pipeThrough(new DecompressionStream('deflate')).getReader();
  const parts = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    if ((size += value.length) > MOST) {
      reader.cancel().catch(() => {});
      throw new Error('This is too large when it is unpacked.');
    }
  }
  return new Uint8Array(await new Response(new Blob(parts)).arrayBuffer());
}
