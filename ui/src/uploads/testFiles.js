// SPDX-License-Identifier: MPL-2.0

// The parts of picture files for tests, one character for each byte.
import { crc32 } from './pngChunks.js';

export const bytes = (text) => Uint8Array.from(text, (c) => c.charCodeAt(0));
/** A number with the largest part first. */
export const be = (n, size = 4) => Array.from({ length: size }, (_, i) => String.fromCharCode(Math.floor(n / 256 ** (size - 1 - i)) % 256)).join('');

export const chunk = (type, data) => be(data.length) + type + data + be(crc32(bytes(type + data)));
export const png = (...chunks) => bytes(`\x89PNG\r\n\x1a\n${chunks.join('')}${chunk('IEND', '')}`);
export const segment = (marker, data) => `\xff${marker}${be(data.length + 2, 2)}${data}`;
export const jpeg = (...segments) => `\xff\xd8${segments.join('')}${segment('\xda', '\0')}abc\xff\0d\xff\xd0e\xff\xd9`;
export const XMP = 'http://ns.adobe.com/xap/1.0/\0';

/** Exif with entries of `[tag, type, count, value]`, big endian. */
export const exif = (entries, behind = '', next = 0) => `MM\0*${be(8)}${directory(entries, next)}${behind}`;
export const directory = (entries, next = 0) => `${be(entries.length, 2)}${entries.map(([tag, type, count, value]) => be(tag, 2) + be(type, 2) + be(count) + (typeof value === 'string' ? value.padEnd(4, '\0') : be(value))).join('')}${be(next)}`;
/** The latitude 5, for a GPS directory at `at`. */
export const gpsAt = (at) => `${be(1, 2)}${be(2, 2)}${be(5, 2)}${be(1)}${be(at + 18)}${be(0)}${be(12)}${be(1)}`;
export const withGps = (next) => exif([[0x0112, 3, 1, '\0\x06'], [0x8825, 4, 1, 38]], gpsAt(38), next);

export const box = (type, data) => be(data.length + 8) + type + data;
/** Its length needs 64 bits, or is written as if. */
export const wideBox = (type, data) => be(1) + type + be(data.length + 16, 8) + data;
export const uuid = (hex) => hex.replace(/-/g, '').replace(/../g, (h) => String.fromCharCode(parseInt(h, 16)));

/** Content Credentials with one statement, as c2pa-rs writes them. */
export const credentials = (content, type = 'json') => {
  const about = (kind, label) => box('jumd', `${kind}\0\x11\0\x10\x80\0\0\xaa\0\x38\x9b\x71\x03${label}\0`);
  return box('jumb', about('c2pa', 'c2pa') + box('jumb', about('c2ma', 'urn:uuid:1') + box('jumb', about(type.padEnd(4), 'stds.exif') + box(type, content))));
};
/** In a JPEG, in segments with `size` bytes each. */
export const inSegments = (store, size = 1e4) => {
  const parts = Array.from({ length: Math.ceil(store.length / size) }, (_, i) => store.slice(i * size, (i + 1) * size));
  return parts.map((part, i) => segment('\xeb', `JP\x02\x11${be(i + 1)}${i ? store.slice(0, 8) : ''}${part}`));
};
/** In a HEIC, AVIF or film. */
export const credentialsBox = (store) => box('uuid', `${uuid('d8fec3d6-1b0e-483c-9297-5828877ec481')}${be(0)}manifest\0${be(0, 8)}${store}`);
