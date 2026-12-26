// SPDX-License-Identifier: MPL-2.0

// Takes the place where a photo was taken out of its file: the GPS data of
// Exif, and the coordinates, streets, cities and countries of XMP and IPTC.
//
// The picture is never drawn anew. The data is found by the structure of the
// file and overwritten where it stands, so all else stays as it is: pixels,
// colors, orientation, author, and every offset from one part of the file to
// another. Then the result is searched again, more loosely than by structure.
// What cannot be read or is still found is never passed over in silence.
import { latin } from './bytes.js';
import { chunkOf, crc32, deflated, inflated } from './pngChunks.js';

const viewOf = (bytes) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

/** The file is not as its kind says, or in a way that is not known here. */
class Unreadable extends Error {}
const need = (fine) => {
  if (!fine) throw new Unreadable('The data of this photo cannot be read.');
};

// ---- the data -----------------------------------------------------------------
// Each of these overwrites the places in one block of data and returns whether
// there were any.

const GPS = 0x8825;
/** Of the GPS data: the version, times, the map and the way of measuring. They name no place. */
const NO_PLACE = new Set([0, 7, 8, 9, 10, 11, 18, 29, 30, 31]);
const SIZES = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8, 4];

/** Exif is a TIFF file of its own. @param {Uint8Array} bytes */
function tiff(bytes) {
  const view = viewOf(bytes);
  const little = bytes[0] === 0x49;
  need(bytes.length >= 8 && /^(II\*\0|MM\0\*)/.test(latin(bytes.subarray(0, 4))));
  let found = false;
  const seen = new Set();
  const waiting = [view.getUint32(4, little)];
  for (let first = true; waiting.length && seen.size < 64; first = false) {
    const start = waiting.shift();
    const count = start + 2 <= bytes.length ? view.getUint16(start, little) : 0;
    // Cameras leave nonsense behind the first directory, but not in it.
    if (first) need(start >= 8 && start + 2 + 12 * count <= bytes.length);
    if (seen.has(start) || start < 8 || start + 2 + 12 * count > bytes.length) continue;
    seen.add(start);
    const valueAt = (entry) => {
      const size = (SIZES[view.getUint16(entry + 2, little)] ?? 1) * view.getUint32(entry + 4, little);
      const at = size > 4 ? view.getUint32(entry + 8, little) : entry + 8;
      return bytes.subarray(Math.min(at, bytes.length), Math.min(at + size, bytes.length));
    };
    let left = count;
    for (let i = 0; i < left; i++) {
      const entry = start + 2 + 12 * i;
      const tag = view.getUint16(entry, little);
      if (NESTED[tag]) found = NESTED[tag](valueAt(entry)) || found;
      else if (tag === 0x014a) {
        const list = valueAt(entry);
        for (let at = 0; at + 4 <= list.length && at < 64; at += 4) waiting.push(viewOf(list).getUint32(at, little));
      } else if (tag === GPS && wipeGps(view.getUint32(entry + 8, little))) {
        found = true;
        // Without the entry, the rest moves up, with the offset after it.
        const end = start + 2 + 12 * left + 4;
        bytes.copyWithin(entry, entry + 12, Math.min(end, bytes.length));
        bytes.fill(0, Math.min(end, bytes.length) - 12, end);
        view.setUint16(start, --left, little);
        i--;
      }
    }
    const next = start + 2 + 12 * left;
    if (next + 4 <= bytes.length && view.getUint32(next, little)) waiting.push(view.getUint32(next, little));

    function wipeGps(at) {
      if (at < 8 || at + 2 > bytes.length) return false;
      const entries = view.getUint16(at, little);
      need(at + 2 + 12 * entries <= bytes.length);
      const all = Array.from({ length: entries }, (_, i) => at + 2 + 12 * i);
      if (all.every((entry) => NO_PLACE.has(view.getUint16(entry, little)))) return false;
      let total = 0;
      for (const entry of all) {
        const value = valueAt(entry);
        need((total += value.length) <= bytes.length);
        // Nothing of the directory that names it.
        const from = value.byteOffset - bytes.byteOffset;
        need(from >= start + 2 + 12 * count || from + value.length <= start);
        value.fill(0);
      }
      bytes.fill(0, at, Math.min(at + 2 + 12 * entries + 4, bytes.length));
      return true;
    }
  }
  return found;
}

const NAMES = '(?:G[Pp][Ss](?!VersionID|TimeStamp|DateStamp|MapDatum|Differential)\\w*|[Ll]at|[Ll]ong?|[Ll]atitude|[Ll]ongitude|City|State|ProvinceState|Country|CountryCode|CountryName|Sub-?[Ll]ocation|WorldRegion|Location(?:Created|Shown|Name|Id)?)';
const ATTRIBUTE = new RegExp(`\\s[\\w.-]{1,40}:${NAMES}\\s*=\\s*("[^"]*"|'[^']*')`, 'g');
const ELEMENT = new RegExp(`<([\\w.-]{1,40}:${NAMES})(?=[\\s/>])[^>]*>`, 'g');
export const isPlaceName = (name) => new RegExp(`^[\\w.-]+:${NAMES}$`).test(name);

/** Overwrite the places in XMP, which may stand anywhere in `bytes`. */
function placesInText(bytes) {
  // One character for each byte, so that they are at the same place.
  const text = latin(bytes);
  let found = false;
  const blank = (from, to) => {
    found = true;
    bytes.fill(0x20, from, to);
  };
  for (const m of text.matchAll(ATTRIBUTE)) if (m[1].slice(1, -1).trim()) blank(m.index, m.index + m[0].length);
  ELEMENT.lastIndex = 0;
  for (let m; (m = ELEMENT.exec(text)); ) {
    if (m[0].endsWith('/>')) continue;
    const close = text.indexOf(`</${m[1]}`, ELEMENT.lastIndex);
    const end = text.indexOf('>', close) + 1;
    need(close >= 0 && end > 0);
    if (text.slice(ELEMENT.lastIndex, close).replace(/<[^>]*>/g, '').trim()) blank(m.index, end);
    ELEMENT.lastIndex = end;
  }
  return found;
}
function xmp(bytes) {
  // Not in UTF-8.
  need(!bytes.subarray(0, 64).includes(0));
  return placesInText(bytes);
}

/** Content location, city, part of it, state, and country with its code. */
const IPTC_PLACES = new Set([26, 27, 90, 92, 95, 100, 101]);
function iptc(bytes) {
  const view = viewOf(bytes);
  let found = false;
  let at = 0;
  let kept = 0;
  while (at + 5 <= bytes.length && bytes[at] === 0x1c) {
    let size = view.getUint16(at + 3);
    let head = 5;
    if (size & 0x8000) {
      head += size & 0x7fff;
      need(head === 9 && at + 9 <= bytes.length);
      size = view.getUint32(at + 5);
    }
    const end = at + head + size;
    need(end <= bytes.length);
    const isPlace = bytes[at + 1] === 2 && IPTC_PLACES.has(bytes[at + 2]) && latin(bytes.subarray(at + head, end)).trim();
    if (isPlace) found = true;
    else {
      bytes.copyWithin(kept, at, end);
      kept += end - at;
    }
    at = end;
  }
  need(bytes.subarray(at).every((b) => !b));
  // Zeros after the last entry are common.
  bytes.fill(0, kept, at);
  return found;
}

/** The blocks of Photoshop: IPTC, and at times Exif and XMP. */
function photoshop(bytes) {
  const view = viewOf(bytes);
  let found = false;
  for (let at = 0; at < bytes.length; ) {
    if (bytes.subarray(at).every((b) => !b)) break;
    need(at + 12 <= bytes.length && /^[A-Za-z0-9]{4}$/.test(latin(bytes.subarray(at, at + 4))));
    const id = view.getUint16(at + 4);
    const size = at + 6 + ((bytes[at + 6] + 2) & ~1);
    need(size + 4 <= bytes.length);
    const from = size + 4;
    const end = from + view.getUint32(size);
    need(end <= bytes.length);
    const scrub = { 0x0404: iptc, 0x0422: tiff, 0x0423: tiff, 0x0424: xmp }[id];
    if (scrub && end > from) found = scrub(bytes.subarray(from, end)) || found;
    at = end + ((end - from) & 1);
  }
  return found;
}
const NESTED = { 0x02bc: xmp, 0x83bb: iptc, 0x8649: photoshop };

/** Exif in HEIC, AVIF and JPEG XL: first how far it is to the TIFF header. */
function exifItem(bytes) {
  need(bytes.length > 4);
  const start = 4 + viewOf(bytes).getUint32(0);
  need(start < bytes.length);
  return tiff(bytes.subarray(start));
}
/** With or without the mark that JPEG puts before it. */
const exifChunk = (bytes) => tiff(latin(bytes.subarray(0, 6)) === 'Exif\0\0' ? bytes.subarray(6) : bytes);

/** A film in or behind a photo: its place is only looked for. */
function film(bytes) {
  need(!/©xyz[^]{4}[+-]\d|location\.ISO6709/.test(latin(bytes)));
  return false;
}

// ---- where it stands ------------------------------------------------------------
// Each of these lists the blocks in one kind of file: `scrub`, and `parts`, the
// stretches [from, to] that make up the block; `seal` is called after a change.
// Or `data`, if it is packed: then `pack` makes what comes in place of `chunk`.

const EXIF = 'Exif\0\0';
const XMP = 'http://ns.adobe.com/xap/1.0/\0';
const MORE_XMP = 'http://ns.adobe.com/xmp/extension/\0';
const PHOTOSHOP = 'Photoshop 3.0\0';

function jpegBlocks(bytes) {
  const blocks = [];
  const view = viewOf(bytes);
  let firstEnd = 0;
  // Other pictures can follow the first one: what is near and far, or brighter colors.
  for (let start = 0; start >= 0; start = nextPicture(bytes, start)) {
    const isFirst = !start;
    const more = new Map();
    const shop = [];
    let at = start + 2;
    while (at < bytes.length) {
      need(bytes[at] === 0xff);
      while (bytes[at] === 0xff) at++;
      const marker = bytes[at++];
      if (marker === 0xd9 || marker === undefined) break;
      if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) continue;
      need(at + 2 <= bytes.length);
      const end = at + view.getUint16(at);
      need(end >= at + 2 && end <= bytes.length);
      const from = at + 2;
      const head = latin(bytes.subarray(from, Math.min(end, from + 40)));
      if (marker === 0xe1 && head.startsWith(EXIF)) blocks.push({ scrub: tiff, parts: [[from + EXIF.length, end]] });
      else if (marker === 0xe1 && head.startsWith(XMP)) blocks.push({ scrub: xmp, parts: [[from + XMP.length, end]] });
      else if (marker === 0xe1 && head.startsWith(MORE_XMP)) {
        const text = from + MORE_XMP.length + 40;
        need(text <= end);
        const id = latin(bytes.subarray(text - 40, text - 8));
        more.set(id, [...(more.get(id) ?? []), { offset: view.getUint32(text - 4), part: [text, end] }]);
      } else if (marker === 0xed && head.startsWith(PHOTOSHOP)) shop.push([from + PHOTOSHOP.length, end]);
      at = end;
      // The picture itself, up to the next marker.
      if (marker === 0xda) while ((at = bytes.indexOf(0xff, at)) >= 0 && (bytes[at + 1] === 0 || (bytes[at + 1] >= 0xd0 && bytes[at + 1] <= 0xd7))) at += 2;
      if (at < 0) at = bytes.length;
    }
    for (const parts of more.values()) blocks.push({ scrub: placesInText, parts: parts.sort((a, b) => a.offset - b.offset).map((p) => p.part) });
    if (shop.length) blocks.push({ scrub: photoshop, parts: shop });
    if (isFirst) firstEnd = at;
    start = Math.max(start, at - 1);
  }
  if (firstEnd < bytes.length) blocks.push({ scrub: film, parts: [[firstEnd, bytes.length]] });
  return blocks;
}
function nextPicture(bytes, from) {
  for (let at = from; (at = bytes.indexOf(0xff, at + 1)) >= 0; ) if (bytes[at + 1] === 0xd8 && bytes[at + 2] === 0xff) return at;
  return -1;
}

async function pngBlocks(bytes) {
  const blocks = [];
  const view = viewOf(bytes);
  for (let at = 8; at < bytes.length; ) {
    need(at + 12 <= bytes.length);
    const from = at + 8;
    const end = from + view.getUint32(at);
    need(end + 4 <= bytes.length);
    const type = latin(bytes.subarray(at + 4, from));
    const chunk = [at, end + 4];
    const seal = (all) => viewOf(all).setUint32(end, crc32(all.subarray(from - 4, end)));
    if (type === 'eXIf') blocks.push({ scrub: exifChunk, parts: [[from, end]], seal });
    else if (['tEXt', 'zTXt', 'iTXt'].includes(type)) {
      const data = bytes.subarray(from, end);
      const nul = (after) => {
        const found = data.indexOf(0, after);
        need(found >= 0);
        return found + 1;
      };
      const key = nul(0);
      const name = latin(data.subarray(0, key - 1));
      const isPacked = type === 'zTXt' || (type === 'iTXt' && data[key] === 1);
      const text = type === 'tEXt' ? key : type === 'zTXt' ? key + 1 : nul(nul(key + 2));
      const pack = async (said) => chunkOf(bytes.subarray(from - 4, from), data.subarray(0, text), isPacked ? await deflated(said) : said);
      const content = isPacked ? await inflated(data.subarray(text)) : data.subarray(text);
      if (isPlaceName(name)) blocks.push({ scrub: () => true, data, chunk, pack: () => new Uint8Array() });
      else if (name.startsWith('Raw profile type ')) blocks.push({ scrub: PROFILES[name.slice(17).toLowerCase()] ?? placesInText, data: fromHex(content), chunk, pack: (clean) => pack(withHex(content, clean)) });
      else if (isPacked) blocks.push({ scrub: placesInText, data: content, chunk, pack });
      else blocks.push({ scrub: placesInText, parts: [[from + text, end]], seal });
    }
    at = end + 4;
    if (type === 'IEND') break;
  }
  return blocks;
}
/** ImageMagick writes a line with the name, one with the length, then hex digits. */
const HEX_HEAD = /^\s*\S+\s+\d+\s/;
function fromHex(bytes) {
  const digits = latin(bytes).replace(HEX_HEAD, '').replace(/\s/g, '');
  need(/^(?:[0-9a-f]{2})*$/i.test(digits));
  return Uint8Array.from({ length: digits.length / 2 }, (_, i) => parseInt(digits.slice(2 * i, 2 * i + 2), 16));
}
/** The same text with the digits of `data`, which is as long as it was. */
function withHex(bytes, data) {
  const text = latin(bytes);
  const [head = ''] = HEX_HEAD.exec(text) ?? [];
  let i = 0;
  const digit = () => {
    const byte = data[i >> 1];
    return (i++ % 2 ? byte & 15 : byte >> 4).toString(16);
  };
  return new TextEncoder().encode(head + text.slice(head.length).replace(/\S/g, digit));
}
const PROFILES = {
  exif: exifChunk,
  app1: (bytes) => (latin(bytes.subarray(0, 6)) === EXIF ? exifChunk(bytes) : placesInText(bytes)),
  iptc: (bytes) => (bytes[0] === 0x1c ? iptc(bytes) : photoshop(latin(bytes.subarray(0, 14)) === PHOTOSHOP ? bytes.subarray(14) : bytes)),
  '8bim': photoshop,
};

function webpBlocks(bytes) {
  const blocks = [];
  for (let at = 12; at + 8 <= bytes.length; ) {
    const from = at + 8;
    const end = from + viewOf(bytes).getUint32(at + 4, true);
    need(end <= bytes.length);
    const scrub = { EXIF: exifChunk, 'XMP ': xmp }[latin(bytes.subarray(at, at + 4))];
    if (scrub && end > from) blocks.push({ scrub, parts: [[from, end]] });
    at = end + ((end - from) & 1);
  }
  return blocks;
}

/** XMP in a GIF is plain text, up to a row of bytes that count down. */
function gifBlocks(bytes) {
  const text = latin(bytes);
  const mark = '!ÿ\x0bXMP DataXMP';
  const from = text.indexOf(mark) + mark.length;
  if (from < mark.length) return [];
  const end = text.indexOf('\x01ÿþ', from);
  need(end >= 0);
  return [{ scrub: xmp, parts: [[from, end]] }];
}

/** The boxes in a part of a HEIC, AVIF or JPEG XL file. */
function boxesIn(bytes, from, to) {
  const view = viewOf(bytes);
  const boxes = [];
  for (let at = from; at < to; ) {
    need(at + 8 <= to);
    let size = view.getUint32(at);
    let head = 8;
    if (size === 1) {
      need(at + 16 <= to);
      size = Number(view.getBigUint64(at + 8));
      head = 16;
    } else if (!size) size = to - at;
    need(size >= head && at + size <= to);
    boxes.push({ type: latin(bytes.subarray(at + 4, at + 8)), from: at + head, end: at + size });
    at += size;
  }
  return boxes;
}

const XMP_BOX = '\xbe\x7a\xcf\xcb\x97\xa9\x42\xe8\x9c\x71\x99\x94\x91\xe3\xaf\xac';
function boxBlocks(bytes) {
  const blocks = [];
  for (const { type, from, end } of boxesIn(bytes, 0, bytes.length)) {
    if (type === 'meta') blocks.push(...itemBlocks(bytes, from, end));
    else if (type === 'Exif') blocks.push({ scrub: exifItem, parts: [[from, end]] });
    else if (type === 'xml ') blocks.push({ scrub: xmp, parts: [[from, end]] });
    else if (type === 'uuid' && String.fromCharCode(...bytes.subarray(from, from + 16)) === XMP_BOX) blocks.push({ scrub: xmp, parts: [[from + 16, end]] });
    // Packed in a way that browsers cannot undo.
    else if (type === 'brob') need(!/^(Exif|xml )/.test(latin(bytes.subarray(from, from + 4))));
    else if (type === 'moov') blocks.push({ scrub: film, parts: [[from, end]] });
  }
  return blocks;
}

/** Exif and XMP are items of their own; a table says where each item is. */
function itemBlocks(bytes, metaFrom, metaEnd) {
  const view = viewOf(bytes);
  const inside = Object.fromEntries(boxesIn(bytes, metaFrom + 4, metaEnd).map((b) => [b.type, b]));
  if (!inside.iinf) return [];
  const wanted = new Map();
  const { from: info } = inside.iinf;
  for (const { type, from, end } of boxesIn(bytes, info + (bytes[info] ? 8 : 6), inside.iinf.end)) {
    if (type !== 'infe' || bytes[from] < 2) continue;
    const wide = bytes[from] === 3 ? 2 : 0;
    const id = wide ? view.getUint32(from + 4) : view.getUint16(from + 4);
    const kind = latin(bytes.subarray(from + 8 + wide, from + 12 + wide));
    const [, mime = '', packed = ''] = latin(bytes.subarray(from + 12 + wide, end)).split('\0');
    if (kind === 'Exif') wanted.set(id, exifItem);
    else if (kind === 'mime') {
      need(!packed);
      wanted.set(id, /xml/i.test(mime) ? xmp : placesInText);
    }
  }
  if (!wanted.size) return [];
  need(inside.iloc);

  const { from: table, end: tableEnd } = inside.iloc;
  let at = table + 4;
  const take = (size) => {
    need(at + size <= tableEnd && [0, 2, 4, 8].includes(size));
    const value = size === 0 ? 0 : size === 2 ? view.getUint16(at) : size === 4 ? view.getUint32(at) : Number(view.getBigUint64(at));
    at += size;
    return value;
  };
  const version = bytes[table];
  need(version <= 2);
  const sizes = take(2);
  const [offsetSize, lengthSize, baseSize, indexSize] = [12, 8, 4, 0].map((shift) => (sizes >> shift) & 15);
  const idSize = version === 2 ? 4 : 2;
  const blocks = [];
  for (let items = take(idSize); items > 0; items--) {
    const id = take(idSize);
    const method = version ? take(2) & 15 : 0;
    const elsewhere = take(2);
    const base = take(baseSize);
    const parts = [];
    for (let extents = take(2); extents > 0; extents--) {
      if (version) take(indexSize);
      const offset = base + take(offsetSize);
      parts.push([offset, offset + take(lengthSize)]);
    }
    const scrub = wanted.get(id);
    if (!scrub) continue;
    wanted.delete(id);
    // In the file, or in a box of this one.
    need(!elsewhere && (method === 0 || (method === 1 && inside.idat)));
    const [start, limit] = method ? [inside.idat.from, inside.idat.end] : [0, bytes.length];
    const real = parts.map((part) => part.map((n) => n + start));
    need(real.length && real.every(([from, end]) => end > from && end <= limit));
    blocks.push({ scrub, parts: real });
  }
  need(!wanted.size);
  return blocks;
}

const BLOCKS = {
  jpeg: jpegBlocks,
  png: pngBlocks,
  webp: webpBlocks,
  gif: gifBlocks,
  avif: boxBlocks,
  heic: boxBlocks,
  jxl: boxBlocks,
  tiff: (bytes) => [{ scrub: tiff, parts: [[0, bytes.length]] }],
};

// ---- all together ---------------------------------------------------------------

/** Overwrite what is found. @returns {Promise<{ bytes: Uint8Array, found: boolean }>} */
async function scrubbed(bytes, kind) {
  let found = false;
  // What stays, and new chunks in between.
  const pieces = [];
  let done = 0;
  for (const { scrub, parts, data, chunk, pack, seal } of await BLOCKS[kind](bytes)) {
    // One block can stand in several parts, and what we look for across them.
    const block = data?.slice() ?? joined(parts.map(([from, end]) => bytes.subarray(from, end)));
    if (!scrub(block)) continue;
    found = true;
    if (chunk) {
      pieces.push(bytes.subarray(done, chunk[0]), await pack(block));
      [, done] = chunk;
      continue;
    }
    let at = 0;
    for (const [from, end] of parts) {
      bytes.set(block.subarray(at, at + end - from), from);
      at += end - from;
    }
    seal?.(bytes);
  }
  return { bytes: done ? joined([...pieces, bytes.subarray(done)]) : bytes, found };
}
function joined(parts) {
  const all = new Uint8Array(parts.reduce((sum, p) => sum + p.length, 0));
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.length;
  }
  return all;
}

/** Whether a place is anywhere in the file, as far as one can tell without its structure. */
function looksPlaced(bytes) {
  const copy = bytes.slice();
  if (placesInText(copy)) return true;
  const text = latin(bytes);
  const after = (mark, scrub) => {
    for (let at = -1; (at = text.indexOf(mark, at + 1)) >= 0; ) if (scrub(bytes.slice(at + mark.length, at + mark.length + 2 ** 20))) return true;
    return false;
  };
  return after(EXIF, (rest) => /^(II\*\0|MM\0\*)/.test(latin(rest.subarray(0, 4))) && tiff(rest));
}

/**
 * The photo without its place.
 * @param {Uint8Array} original it is not changed
 * @param {string} kind a key of BLOCKS
 * @returns {Promise<{ place: 'none' } | { place: 'removed', bytes: Uint8Array } | { place: 'unsure' }>}
 *   'unsure': it could not be read, or there may be one still
 */
export async function withoutPlace(original, kind) {
  try {
    const { bytes, found } = await scrubbed(original.slice(), kind);
    if ((await scrubbed(bytes.slice(), kind)).found || looksPlaced(bytes)) return { place: 'unsure' };
    return found ? { place: 'removed', bytes } : { place: 'none' };
  } catch {
    return { place: 'unsure' };
  }
}
