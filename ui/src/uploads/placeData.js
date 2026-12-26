// SPDX-License-Identifier: MPL-2.0

// Places in the data that photos carry: Exif, IPTC and the blocks of
// Photoshop. Each function overwrites the places in one block and returns
// whether there were any.
import { isTiff, latin, need, valueOf, viewOf } from './bytes.js';
import { credentialsTell } from './credentials.js';
import { adobe, kodakGps, makerNote } from './placeNotes.js';
import { placesInText } from './placeText.js';

/** What was read of each block so far, by its buffer. Entries can point to the same data again and again. */
const work = new WeakMap();
function spend(bytes, amount) {
  const spent = (work.get(bytes.buffer) ?? 0) + amount;
  work.set(bytes.buffer, spent);
  need(spent <= 8 * bytes.buffer.byteLength + 2 ** 20);
}

const GPS = 0x8825;
const EXIF_PART = 0x8769;
const KODAK_PART = 0x8290;
const CAMERA = 0x927c;
const ADOBE = 0xc634;
/** In a DNG: the file of the camera as it was, packed. */
const ORIGINAL = 0xc68c;
const PARTS = 0x014a;
const CREDENTIALS = 0xcd41;
/** GeoTIFF: the picture is a map. */
const MAP = new Set([33550, 33920, 33922, 34264, 34735]);
/** Of the GPS data: the version, times, the map and the way of measuring. They name no place. */
const NO_PLACE = new Set([0, 7, 8, 9, 10, 11, 18, 29, 30, 31]);

/** Exif is a TIFF file of its own. @param {Uint8Array} bytes */
export function tiff(bytes) {
  const view = viewOf(bytes);
  const little = bytes[0] === 0x49;
  need(bytes.length >= 8 && isTiff(bytes));
  // The work to begin with, for a file full of beginnings.
  spend(bytes, 1024);
  let found = false;
  let signed = false;
  const valueAt = (entry) => valueOf(bytes, entry, little);
  const seen = new Set();
  const waiting = [view.getUint32(4, little)];
  for (let first = true; waiting.length; first = false) {
    const start = waiting.shift();
    const count = start + 2 <= bytes.length ? view.getUint16(start, little) : 0;
    const end = start + 2 + 12 * count;
    // Cameras leave nonsense behind the first directory, but not in it.
    if (first) need(start >= 8 && end <= bytes.length);
    if (seen.has(start) || start < 8 || end > bytes.length) continue;
    seen.add(start);
    need(seen.size <= 64);
    spend(bytes, 12 * count);
    let left = count;
    for (let i = 0; i < left; i++) {
      const entry = start + 2 + 12 * i;
      const tag = view.getUint16(entry, little);
      if (NESTED[tag]) {
        const value = valueAt(entry);
        spend(bytes, value.length);
        found = NESTED[tag](value) || found;
      } else if (tag === PARTS) {
        const list = valueAt(entry);
        need(list.length <= 256);
        for (let at = 0; at + 4 <= list.length; at += 4) waiting.push(viewOf(list).getUint32(at, little));
      } else if (tag === EXIF_PART || tag === KODAK_PART) waiting.push(view.getUint32(entry + 8, little));
      else if (tag === CAMERA || tag === ADOBE) {
        const note = valueAt(entry);
        spend(bytes, note.length);
        found = (tag === CAMERA ? makerNote(bytes, note, little) : adobe(bytes, note)) || found;
      } else if (tag === CREDENTIALS) {
        const value = valueAt(entry);
        spend(bytes, value.length);
        signed = true;
        // They cannot be cut out here.
        need(!credentialsTell(value));
      } else if (MAP.has(tag) || tag === ORIGINAL) need(false);
      else if (tag === GPS && wipeGps(view.getUint32(entry + 8, little), start, end)) {
        found = true;
        // Without the entry, the rest moves up, with the offset after it.
        const last = Math.min(start + 2 + 12 * left + 4, bytes.length);
        spend(bytes, last - entry);
        bytes.copyWithin(entry, entry + 12, last);
        bytes.fill(0, last - 12, last);
        view.setUint16(start, --left, little);
        i--;
      }
    }
    const next = start + 2 + 12 * left;
    if (next + 4 <= bytes.length && view.getUint32(next, little)) waiting.push(view.getUint32(next, little));
  }
  need(!(signed && found));
  return found;

  /** Clear the GPS directory at `at`, which one from `start` to `end` names. */
  function wipeGps(at, start, end) {
    if (at < 8 || at + 2 > bytes.length) return false;
    const entries = view.getUint16(at, little);
    const last = at + 2 + 12 * entries;
    need(last <= bytes.length);
    spend(bytes, 12 * entries);
    const all = Array.from({ length: entries }, (_, i) => at + 2 + 12 * i);
    if (all.every((entry) => NO_PLACE.has(view.getUint16(entry, little)))) return false;
    // Nothing of the directory that names it.
    const isApart = (from, to) => from >= end || to <= start;
    need(isApart(at, last));
    for (const value of all.map(valueAt)) {
      spend(bytes, value.length);
      const from = value.byteOffset - bytes.byteOffset;
      need(isApart(from, from + value.length));
      value.fill(0);
    }
    bytes.fill(0, at, last);
    return true;
  }
}

/** What stands before XMP in a JPEG, and at times where it has no use. */
export const XMP = 'http://ns.adobe.com/xap/1.0/\0';
export function xmp(bytes) {
  if (latin(bytes.subarray(0, XMP.length)) === XMP) bytes = bytes.subarray(XMP.length);
  // Not in UTF-8.
  need(!bytes.subarray(0, 64).includes(0));
  return placesInText(bytes);
}

/** Content location, city, part of it, state, and country with its code. */
const IPTC_PLACES = new Set([26, 27, 90, 92, 95, 100, 101]);
export function iptc(bytes) {
  const view = viewOf(bytes);
  let found = false;
  let at = 0;
  let kept = 0;
  while (at + 5 <= bytes.length && bytes[at] === 0x1c) {
    let size = view.getUint16(at + 3);
    let head = 5;
    if (size & 0x8000) {
      need(size === 0x8004 && at + 9 <= bytes.length);
      head = 9;
      size = view.getUint32(at + 5);
    }
    const end = at + head + size;
    need(end <= bytes.length);
    const isPlace = bytes[at + 1] === 2 && IPTC_PLACES.has(bytes[at + 2]) && latin(bytes.subarray(at + head, end)).trim();
    if (isPlace) found = true;
    else {
      if (found) bytes.copyWithin(kept, at, end);
      kept += end - at;
    }
    at = end;
  }
  // Zeros after the last entry are common.
  need(bytes.subarray(at).every((b) => !b));
  bytes.fill(0, kept, at);
  return found;
}

/** Whether IPTC anywhere names a place: programs also put it behind a photo, or in notes of their own. */
export function iptcTells(bytes, text) {
  for (const { index } of text.matchAll(/\x1c\x02[\x1a\x1b\x5a\x5c\x5f\x64\x65]\0[^][^\0-\x20]{2}/g)) {
    const end = index + 5 + bytes[index + 4];
    // Then comes another entry, or nothing.
    if (end <= bytes.length && !(bytes[end] && bytes[end] !== 0x1c) && !/[\0-\x1f]/.test(text.slice(index + 5, end))) return true;
  }
  return false;
}

/** The blocks of Photoshop: IPTC, and at times Exif and XMP. */
export function photoshop(bytes) {
  const view = viewOf(bytes);
  let found = false;
  for (let at = 0; at < bytes.length; ) {
    if (!bytes[at]) {
      need(bytes.subarray(at).every((b) => !b));
      break;
    }
    need(at + 12 <= bytes.length);
    const size = at + 6 + ((bytes[at + 6] + 2) & ~1);
    need(size + 4 <= bytes.length);
    const from = size + 4;
    const end = from + view.getUint32(size);
    need(end <= bytes.length);
    const scrub = { 0x0404: iptc, 0x0422: tiff, 0x0423: tiff, 0x0424: xmp }[view.getUint16(at + 4)];
    if (scrub && end > from) {
      spend(bytes, end - from);
      found = scrub(bytes.subarray(from, end)) || found;
    }
    at = end + ((end - from) & 1);
  }
  return found;
}
const NESTED = { 0x02bc: xmp, 0x0402: kodakGps, 0x83bb: iptc, 0x8649: photoshop };

/** Exif in HEIC, AVIF and JPEG XL: first how far it is to the TIFF header. */
export function exifItem(bytes) {
  need(bytes.length > 4);
  const start = 4 + viewOf(bytes).getUint32(0);
  need(start < bytes.length);
  return tiff(bytes.subarray(start));
}
/** With or without the mark that JPEG puts before it. */
export const exifChunk = (bytes) => tiff(latin(bytes.subarray(0, 6)) === 'Exif\0\0' ? bytes.subarray(6) : bytes);
