// SPDX-License-Identifier: MPL-2.0

/** Bytes as text with one character for each, at the same place. @param {Uint8Array} bytes */
export const latin = (bytes) => new TextDecoder('latin1').decode(bytes);
