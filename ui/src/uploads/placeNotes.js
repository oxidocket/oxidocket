// SPDX-License-Identifier: MPL-2.0

// Places in the data that cameras write in their own ways: Panasonic, Leica,
// Nikon, Samsung, Kodak, FLIR and GoPro. ExifTool describes them, and its lists
// of tags say which ones name a place. (Photos by DJI have theirs in Exif and
// XMP.) What else cameras note for themselves stays. So the list of uploads
// claims only what is looked for, and says what is not (UploadList.svelte).
import { isTiff, latin, need, sizeOf, valueOf, viewOf } from './bytes.js';

/** More than any of these places has. Many entries can point to the same data, and each of them is read. */
const MOST = 4096;
/** Whether a field of text has any, and not dashes for none. */
const says = (value) => /^(?!-+(?:\0|$))[^\0-\x1f\xff]{2}/.test(latin(value.subarray(0, 64)));
const isEmpty = (value) => !value.some((b) => b && b !== 0x20 && b !== 0x2d);
/** @param {(value: Uint8Array) => boolean} tells @param {number} [from] where the place starts in a value */
const clears = (tells, from = 0) => (value) => tells(value) && !!value.fill(0, from);

/** Location, country, state, city, landmark, and city again. */
const PANASONIC = Object.fromEntries([0x67, 0x69, 0x6b, 0x6d, 0x6f, 0x80].map((tag) => [tag, clears(says)]));
/** After the version and the kind of letters: a country in three letters, how exact it is, and a name. */
const NIKON = { 0x39: clears((v) => !isEmpty(v.subarray(5, 8)) || !isEmpty(v.subarray(9)), 5) };
/** The names of the place. */
const SAMSUNG = { 0x30: clears((v) => !isEmpty(v)), 0x31: clears((v) => !isEmpty(v)) };
export const kodakGps = clears((v) => !isEmpty(v));

/** How long the name is before the directory that Panasonic writes, also for Leica. */
const headOf = (text) => /^(?:Panasonic\0\0\0|LEICA CAMERA AG\0..|LEICA\0\0\0)/s.exec(text)?.[0].length ?? 0;

/** The entries of a directory. Its order of bytes is not always that of the photo: a wrong one gives far too many. */
function entriesAt(bytes, start, little) {
  need(start + 2 <= bytes.length);
  const view = viewOf(bytes);
  if (view.getUint16(start, little) > view.getUint16(start, !little)) little = !little;
  const count = view.getUint16(start, little);
  const end = start + 2 + 12 * count;
  need(end <= bytes.length);
  return { little, end, entries: Array.from({ length: count }, (_, i) => ({ tag: view.getUint16(start + 2 + 12 * i, little), at: start + 2 + 12 * i })) };
}

/** Nobody says from where the values are counted, but the first one follows the directory, whose entries stand at `all`. */
function shiftsOf(bytes, all, little) {
  const view = viewOf(bytes);
  const first = all.reduce((least, at) => (sizeOf(bytes, at, little) > 4 ? Math.min(least, view.getUint32(at + 8, little)) : least), Infinity);
  const end = all.length ? all.at(-1) + 12 : 0;
  return first === Infinity ? [] : [end - first, end + 4 - first];
}

/**
 * Clear the places `tags` of a directory. Its values stand between it and `limit`.
 * @param {number[]} [shifts] from where they may be counted. Only one of them can be right.
 */
function clearIn(bytes, start, little, tags, limit = bytes.length, shifts = [0]) {
  const { entries, end, ...order } = entriesAt(bytes, start, little);
  need(end <= limit);
  let found = false;
  const likely = shifts.length > 1 ? shiftsOf(bytes, entries.map((e) => e.at), order.little).filter((shift) => shifts.includes(shift)) : [];
  if (likely.length) shifts = likely;
  for (const { tag, at } of entries) {
    if (!tags[tag]) continue;
    const values = shifts.map((shift) => valueOf(bytes, at, order.little, shift)).filter((value) => {
      const from = value.byteOffset - bytes.byteOffset;
      return value.length === sizeOf(bytes, at, order.little) && (from === at + 8 || (from >= end && from + value.length <= limit));
    });
    // Else another program has moved it without care.
    need(values.length && values[0].length <= MOST && values.every((v) => v.byteOffset === values[0].byteOffset));
    const [value] = values;
    found = tags[tag](value) || found;
  }
  return found;
}

/** The notes of a camera (`note`) in Exif (`bytes`). @param {number} [shift] how far they were moved, if someone wrote it down */
export function makerNote(bytes, note, little, shift = 0) {
  const head = latin(note.subarray(0, 24));
  const at = note.byteOffset - bytes.byteOffset;
  if (head.startsWith('Nikon\0\x02')) {
    const own = note.subarray(10);
    need(own.length >= 8 && isTiff(own));
    return clearIn(own, viewOf(own).getUint32(4, own[0] === 0x49), own[0] === 0x49, NIKON);
  }
  if (headOf(head)) return clearIn(bytes, at + headOf(head), little, PANASONIC, at + note.length, [shift]);
  if (/^(?:\0.\0\x01\0\x07\0{3}\x04|.\0\x01\0\x07\0\x04\0{3})0100/s.test(head)) {
    return clearIn(bytes, at, little, SAMSUNG, at + note.length, [shift, at]);
  }
  return false;
}

/** What Adobe's programs keep in a DNG (`data` in `bytes`): records with a name and a size. One is the notes of the camera, with the order of their bytes and where they stood before. */
export function adobe(bytes, data) {
  if (latin(data.subarray(0, 6)) !== 'Adobe\0') return false;
  const view = viewOf(data);
  let found = false;
  for (let at = 6; at + 8 <= data.length; ) {
    const name = latin(data.subarray(at, at + 4));
    const from = at + 8;
    const end = from + view.getUint32(at + 4);
    need(end <= data.length);
    // Kodak's are in a form of their own.
    need(name !== 'Koda');
    if (name === 'MakN' && end - from > 6) {
      // Some versions put 12 bytes more before them.
      const start = from + (end - from >= 18 && view.getUint32(from + 6) === 1 ? 18 : 6);
      const note = data.subarray(start, end);
      found = makerNote(bytes, note, data[from] === 0x49, note.byteOffset - bytes.byteOffset - view.getUint32(from + 2)) || found;
    }
    at = end + (end % 2);
  }
  return found;
}

/** The records of a thermal camera by FLIR. One of them is where it was. */
export function flir(bytes) {
  need(bytes.length >= 64 && /^[AF]FF\0/.test(latin(bytes.subarray(0, 4))));
  const view = viewOf(bytes);
  // Its version tells in which order the bytes are.
  const little = view.getUint32(20) >= 200;
  const version = view.getUint32(20, little);
  need(version >= 100 && version < 200);
  const [start, count] = [view.getUint32(24, little), view.getUint32(28, little)];
  need(start + 32 * count <= bytes.length);
  let found = false;
  for (let at = start; at < start + 32 * count; at += 32) {
    if (view.getUint16(at, little) !== 0x2b) continue;
    const from = view.getUint32(at + 12, little);
    const record = bytes.subarray(from, from + view.getUint32(at + 16, little));
    need(record.length >= 32 && record.length <= MOST && record.length === view.getUint32(at + 16, little));
    // Whether it is valid, and the degrees.
    if (!record.subarray(0, 4).some(Boolean) && !record.subarray(16, 32).some(Boolean)) continue;
    found = true;
    record.fill(0);
    // No checksum.
    view.setUint32(at + 28, 0);
  }
  return found;
}

const GOPRO = /^(?:GPS[59]|GPRI|GLPI)$/;
/** Records in records, each with a name, a type, and how much there is. */
export function goPro(bytes) {
  const view = viewOf(bytes);
  let found = false;
  for (let at = 0; at + 8 <= bytes.length; ) {
    const name = latin(bytes.subarray(at, at + 4));
    if (name === '\0\0\0\0') {
      at += 4;
      continue;
    }
    need(/^[-\w ]{4}$/.test(name));
    const from = at + 8;
    // The records inside of this one come next.
    if (!bytes[at + 4]) {
      at = from;
      continue;
    }
    const end = from + bytes[at + 5] * view.getUint16(at + 6);
    need(end <= bytes.length);
    if (GOPRO.test(name) && bytes.subarray(from, end).some(Boolean)) {
      found = true;
      bytes.fill(0, from, end);
    }
    at = (end + 3) & ~3;
  }
  return found;
}

/** Behind photos from Samsung phones: the number of the country whose network it used. */
const COUNTRY = /\xa1\x0a\x08\0{3}MCC_Data(?!000)\d{3}/g;
/** @returns {{ scrub: (bytes: Uint8Array) => boolean, parts: [number, number][] }[]} */
export const countryBlocks = (bytes) => [...latin(bytes).matchAll(COUNTRY)].map(({ index, 0: { length } }) => ({ scrub: (digits) => !!digits.fill(0x30), parts: [[index + length - 3, index + length]] }));

/** Whether the notes of a camera tell a place, wherever they stand. */
export function notesTell(bytes, text) {
  if (text.search(COUNTRY) >= 0) return true;
  // Of FLIR: valid, a version, and the sides of the world.
  if (/(?:\0{3}\x01|\x01\0{3})[\x01-\x04][^]{3}[NS]\0[EW]\0/.test(text)) return true;
  for (const { index } of text.matchAll(/(?:GPS[59]|GPRI|GLPI)[?JLSls][^]{3}/g)) {
    const size = bytes[index + 5] * (256 * bytes[index + 6] + bytes[index + 7]);
    if (bytes.subarray(index + 8, index + 8 + Math.min(size, 64)).some(Boolean)) return true;
  }
  let work = 0;
  for (const { index } of text.matchAll(/Panasonic\0\0\0|LEICA CAMERA AG\0|LEICA\0\0\0/g)) {
    const start = index + headOf(text.slice(index, index + 20));
    if (start + 2 > bytes.length) continue;
    const view = viewOf(bytes);
    const little = view.getUint16(start, true) < view.getUint16(start);
    const count = view.getUint16(start, little);
    const end = start + 2 + 12 * count;
    if (end > bytes.length || count > 1000) continue;
    need((work += count) < 1e6);
    const all = Array.from({ length: count }, (_, i) => start + 2 + 12 * i);
    const shifts = shiftsOf(bytes, all, little);
    for (const at of all) if (PANASONIC[view.getUint16(at, little)] && shifts.some((shift) => says(valueOf(bytes, at, little, shift)))) return true;
  }
  return false;
}
