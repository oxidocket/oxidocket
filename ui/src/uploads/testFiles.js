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
/** `number`: writes a number in its order of bytes. */
export const directory = (entries, next = 0, number = be) => `${number(entries.length, 2)}${entries.map(([tag, type, count, value]) => number(tag, 2) + number(type, 2) + number(count) + (typeof value === 'string' ? value.padEnd(4, '\0') : number(value))).join('')}${number(next)}`;
/** The latitude 5, for a GPS directory at `at`. */
export const gpsAt = (at) => `${be(1, 2)}${be(2, 2)}${be(5, 2)}${be(1)}${be(at + 18)}${be(0)}${be(12)}${be(1)}`;
export const withGps = (next) => exif([[0x0112, 3, 1, '\0\x06'], [0x8825, 4, 1, 38]], gpsAt(38), next);

// ---- what cameras write in their own ways, as ExifTool describes it (its files Panasonic.pm, Nikon.pm, FLIR.pm and so on) ----
const le = (n, size = 4) => [...be(n, size)].reverse().join('');
/** Exif with the notes of a camera. `write(at)` gives them, for where they stand. */
export const withNote = (write) => exif([[0x8769, 4, 1, 26]], directory([[0x927c, 7, write(44).length, 44]]) + write(44));
/** Fields of text, each with 32 bytes: `{ tag: text }`. `at`: where the directory stands. */
const fields = (tags, at, number) => {
  const all = Object.entries(tags);
  const behind = at + 2 + 12 * all.length + 4;
  return directory(all.map(([tag, text], i) => [Number(tag), 2, text.length > 4 ? 32 : 4, text.length > 4 ? behind + 32 * i : text]), 0, number) + all.map(([, text]) => text.padEnd(32, '\0')).join('');
};
/** `gap`: the values are counted from another point than the header says. */
export const panasonic = (tags, head = 'Panasonic\0\0\0', gap = 0, number = be) => withNote((at) => head + fields(tags, at + head.length + gap, number));
export const nikon = (country, name) => withNote(() => `Nikon\0\x02\x10\0\0MM\0*${be(8)}${directory([[0x39, 7, 72, 26]])}0100\0${country}\0${name.padEnd(63, '\0')}`);
/** `from`: the point from which it counts, the start of the notes or that of Exif. */
export const samsung = (name, from = 0, behind = '', tag = 0x30) => withNote(() => directory([[0x01, 7, 4, '0100'], [tag, 2, 32, 30 + from]]) + name.padEnd(32, '\0') + behind);
export const kodak = (gps) => exif([[0x8290, 4, 1, 26]], directory([[0x0402, 2, 32, 44]]) + gps.padEnd(32, '\0'));
/** A DNG with the notes of a camera as Adobe's programs keep them. `was`: where they stood before. */
export const adobeNote = (note, was, more = '') => {
  const record = `MM${be(was)}${more}${note}`;
  const data = `Adobe\0Test${be(3)}abc\0MakN${be(record.length)}${record}`;
  return exif([[0xc634, 7, data.length, 26]], data);
};
/** Of a FLIR camera: a serial number, and where it was. */
export const flirData = (gps, number = be) =>
  `FFF\0${'test'.padEnd(16, '\0')}${number(100)}${number(64)}${number(2)}`.padEnd(64, '\0') +
  [[0x20, 128, 16], [0x2b, 144, 96]].map(([type, at, size]) => (number(type, 2) + '\0'.repeat(10) + number(at) + number(size)).padEnd(32, '\0')).join('') +
  'serial number 77' +
  gps.padEnd(96, '\0');
export const flirPlace = `${le(1)}\x02\x02\0\0N\0E\0${'\0'.repeat(4)}\x9a\x99\x99\x99\x99\x11\x48\x40\x9a\x99\x99\x99\x99\x19\x27\x40`;
export const flirOrders = { big: be, little: le };
/** In segments with `size` bytes each, as they come: by their numbers, not by where they stand. */
export const flirSegments = (data, size = 1e4) => {
  const parts = Array.from({ length: Math.ceil(data.length / size) }, (_, i) => data.slice(i * size, (i + 1) * size));
  return parts.map((part, i) => segment('\xe1', `FLIR\0\x01${be(i, 1)}${be(parts.length - 1, 1)}${part}`));
};
/** A record of GoPro: a name, a type, and rows of `size` bytes. */
export const gpmf = (name, type, size, data) => name + type + be(size, 1) + be(data.length / size, 2) + data.padEnd(Math.ceil(data.length / 4) * 4, '\0');
export const goPro = (...records) => segment('\xe6', `GoPro\0${gpmf('DEVC', '\0', 1, gpmf('DVNM', 'c', 1, 'Camera') + gpmf('STRM', '\0', 1, records.join('')))}`);
/** Behind the photo of a Samsung phone: the country of its network. */
export const samsungEnd = (code) => {
  const block = `\0\0\xa1\x0a${le(8)}MCC_Data${code}`;
  return `${block}SEFH${le(103)}${le(1)}\0\0\xa1\x0a${le(block.length)}${le(block.length)}${le(24)}SEFT`;
};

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

/** How many files are read just now to know their kind. */
export const reading = { files: 0 };
/** For `vi.mock('…/photos.js')`: the same, but counted in `reading`. */
export const countReading = (photos) => ({
  ...photos,
  kindOfFile: (file) => {
    reading.files++;
    return photos.kindOfFile(file).finally(() => reading.files--);
  },
});
