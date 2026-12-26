// SPDX-License-Identifier: MPL-2.0

// Takes the place where a photo was taken out of its file: the GPS data of
// Exif, and the coordinates, streets, cities and countries of XMP and IPTC.
//
// The picture is never drawn anew. The data is found by the structure of the
// file and overwritten where it stands, so all else stays as it is: pixels,
// colors, orientation, author, and every offset from one part of the file to
// another. Then the result is searched again, more loosely than by structure.
// What cannot be read or is still found is never passed over in silence.
import { isTiff, joined, latin, need, Unreadable, viewOf } from './bytes.js';
import { areCredentials, CREDENTIALS_ID, credentialsTell } from './credentials.js';
import { exifChunk, exifItem, iptc, iptcTells, photoshop, tiff, XMP, xmp } from './placeData.js';
import { countryBlocks, flir, goPro, notesTell } from './placeNotes.js';
import { isPlaceName, placesInText, tellsPlace } from './placeText.js';
import { chunkOf, crc32, deflated, inflated, MOST } from './pngChunks.js';

// ---- where it stands ------------------------------------------------------------
// Each of these lists the blocks in one kind of file: `scrub`, and `parts`, the
// stretches [from, to] that make up the block; `seal` is called after a change.
// Or `data`, if it is packed: then `pack` makes what comes in place of `chunk`.
// Content Credentials have no `scrub` but `wipe`: the stretches to clear if they
// must go, and a `name` [at, text] to write, so that nobody looks for them there.

const EXIF = 'Exif\0\0';
const MORE_XMP = 'http://ns.adobe.com/xmp/extension/\0';
const PHOTOSHOP = 'Photoshop 3.0\0';

/** No photo has more. */
const MANY = 50_000;

function jpegBlocks(bytes) {
  const blocks = [];
  let segments = 0;
  let known = pictureAt(0);
  // More can follow: pictures of what is near and far or of brighter colors, and
  // a film. Much in a film looks like the start of a picture by chance.
  for (let at = known; (at = nextPicture(bytes, at)) >= 0; ) {
    const size = blocks.length;
    try {
      known = pictureAt(at);
      at = known;
    } catch (e) {
      // Right behind another it is a picture, and broken.
      if (!(e instanceof Unreadable) || segments > MANY || at === known) throw e;
      // Elsewhere it is hardly one. `looksPlaced` reads what is in it.
      blocks.length = size;
      at += 3;
    }
  }
  return [...blocks, ...countryBlocks(bytes)];

  /** Read the picture at `start`. @returns {number} where it ends */
  function pictureAt(start) {
    const view = viewOf(bytes);
    const more = new Map();
    const boxes = new Map();
    const shop = [];
    const heat = [];
    const add = (map, key, part) => (map.has(key) ? map.get(key).push(part) : map.set(key, [part]));
    const inOrder = (list) => list.sort((a, b) => a.order - b.order);
    let at = start + 2;
    while (at < bytes.length) {
      need(bytes[at] === 0xff && ++segments <= MANY);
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
        add(more, latin(bytes.subarray(text - 40, text - 8)), { order: view.getUint32(text - 4), part: [text, end] });
      } else if (marker === 0xed && head.startsWith(PHOTOSHOP)) shop.push([from + PHOTOSHOP.length, end]);
      else if (marker === 0xe1 && head.startsWith('FLIR\0') && end - from > 8) heat.push({ order: bytes[from + 6], part: [from + 8, end] });
      else if (marker === 0xe6 && head.startsWith('GoPro\0')) blocks.push({ scrub: goPro, parts: [[from + 6, end]] });
      else if (marker === 0xeb && head.startsWith('JP') && head.slice(12, 16) === 'jumb') add(boxes, head.slice(2, 4), { order: view.getUint32(from + 4), from, end });
      at = end;
      // The picture itself, up to the next marker.
      if (marker === 0xda) while ((at = bytes.indexOf(0xff, at)) >= 0 && (bytes[at + 1] === 0 || (bytes[at + 1] >= 0xd0 && bytes[at + 1] <= 0xd7))) at += 2;
      if (at < 0) at = bytes.length;
    }
    for (const list of more.values()) blocks.push({ scrub: placesInText, parts: inOrder(list).map((p) => p.part) });
    if (shop.length) blocks.push({ scrub: photoshop, parts: shop });
    if (heat.length) blocks.push({ scrub: flir, parts: inOrder(heat).map((p) => p.part) });
    for (const list of boxes.values()) {
      // Each segment says again how long the box is, and what it is.
      const parts = inOrder(list).map(({ from, end }, i) => [i ? Math.min(from + 16, end) : from + 8, end]);
      if (areCredentials(bytes.subarray(...parts[0]))) blocks.push({ parts, wipe: list.map(({ from, end }) => [from, end]) });
    }
    return at;
  }
}
function nextPicture(bytes, from) {
  for (let at = from; (at = bytes.indexOf(0xff, at)) >= 0; at++) if (bytes[at + 1] === 0xd8 && bytes[at + 2] === 0xff) return at;
  return -1;
}

async function pngBlocks(bytes) {
  const blocks = [];
  let room = MOST;
  const view = viewOf(bytes);
  for (let at = 8; at < bytes.length; ) {
    need(at + 12 <= bytes.length);
    const from = at + 8;
    const end = from + view.getUint32(at);
    need(end + 4 <= bytes.length);
    const type = latin(bytes.subarray(at + 4, from));
    const chunk = [at, end + 4];
    const seal = (all) => viewOf(all).setUint32(end, crc32(all.subarray(from - 4, end)));
    need(blocks.length <= MANY);
    if (type === 'caBX') blocks.push({ parts: [[from, end]], chunk, wipe: [] });
    else if (type === 'eXIf') blocks.push({ scrub: exifChunk, parts: [[from, end]], seal });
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
      const content = isPacked ? await inflated(data.subarray(text), room) : data.subarray(text);
      if (isPacked) room -= content.length;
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
const headOf = (bytes) => HEX_HEAD.exec(latin(bytes.subarray(0, 200)))?.[0].length ?? 0;
const isBlank = (b) => b === 32 || (b >= 9 && b <= 13);
function fromHex(bytes) {
  const data = new Uint8Array(bytes.length);
  let digits = 0;
  for (let i = headOf(bytes); i < bytes.length; i++) {
    if (isBlank(bytes[i])) continue;
    const digit = '0123456789abcdef'.indexOf(String.fromCharCode(bytes[i]).toLowerCase());
    need(digit >= 0);
    data[digits >> 1] |= digits++ % 2 ? digit : digit << 4;
  }
  need(digits % 2 === 0);
  return data.slice(0, digits / 2);
}
/** The same text with the digits of `data`, which is as long as it was. */
function withHex(bytes, data) {
  const text = bytes.slice();
  let digits = 0;
  for (let i = headOf(bytes); i < text.length; i++) {
    if (isBlank(text[i])) continue;
    const byte = data[digits >> 1];
    text[i] = '0123456789abcdef'.charCodeAt(digits++ % 2 ? byte & 15 : byte >> 4);
  }
  return text;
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
    const type = latin(bytes.subarray(at, at + 4));
    const scrub = { EXIF: exifChunk, 'XMP ': xmp }[type];
    if (type === 'C2PA') blocks.push({ parts: [[from, end]], wipe: [[from, end]], name: [at, 'JUNK'] });
    else if (scrub && end > from) blocks.push({ scrub, parts: [[from, end]] });
    at = end + ((end - from) & 1);
  }
  return blocks;
}

/** XMP in a GIF is plain text, up to a row of bytes that count down. Credentials are in pieces, each with its length. */
function gifBlocks(bytes) {
  const blocks = [];
  const text = latin(bytes);
  const each = (mark, block) => {
    for (let at = 0; (at = text.indexOf(mark, at)) >= 0; ) at = block(at + mark.length);
  };
  each('!ÿ\x0bXMP DataXMP', (from) => {
    const end = text.indexOf('\x01ÿþ', from);
    need(end >= 0);
    blocks.push({ scrub: xmp, parts: [[from, end]] });
    return end;
  });
  each('!ÿ\x0bC2PA_GIF', (name) => {
    const parts = [];
    let at = name + 3;
    for (; bytes[at]; at += 1 + bytes[at]) parts.push([at + 1, at + 1 + bytes[at]]);
    need(at < bytes.length);
    blocks.push({ parts, wipe: parts, name: [name - 8, 'NOTHING_'] });
    return at;
  });
  return blocks;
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
    boxes.push({ type: latin(bytes.subarray(at + 4, at + 8)), at, from: at + head, end: at + size });
    at += size;
  }
  return boxes;
}

const XMP_BOX = '\xbe\x7a\xcf\xcb\x97\xa9\x42\xe8\x9c\x71\x99\x94\x91\xe3\xaf\xac';
function boxBlocks(bytes) {
  const blocks = countryBlocks(bytes);
  for (const { type, at, from, end } of boxesIn(bytes, 0, bytes.length)) {
    const id = type === 'uuid' ? latinId(bytes.subarray(from, from + 16)) : '';
    const free = { wipe: [[from, end]], name: [at + 4, 'free'] };
    if (type === 'meta') blocks.push(...itemBlocks(bytes, from, end));
    else if (type === 'Exif') blocks.push({ scrub: exifItem, parts: [[from, end]] });
    else if (type === 'xml ') blocks.push({ scrub: xmp, parts: [[from, end]] });
    else if (id === XMP_BOX) blocks.push({ scrub: xmp, parts: [[from + 16, end]] });
    // Before the boxes are a version, what they are for, and an offset.
    else if (id === CREDENTIALS_ID) blocks.push({ parts: [[credentialsIn(bytes, from + 16, end), end]], ...free });
    else if (type === 'jumb') {
      if (areCredentials(bytes.subarray(at, end))) blocks.push({ parts: [[at, end]], ...free });
    }
    // Packed in a way that browsers cannot undo.
    else if (type === 'brob') need(!/^(Exif|xml |jumb)/.test(latin(bytes.subarray(from, from + 4))));
  }
  return blocks;
}

/** Not by `latin`: it reads some bytes above 127 as other characters. */
const latinId = (bytes) => String.fromCharCode(...bytes);
/** Where the first box starts. Without one, all of it is taken for something that is not known. */
function credentialsIn(bytes, from, end) {
  const at = latin(bytes.subarray(from, Math.min(end, from + 256))).indexOf('jumb');
  return at < 4 ? from : from + at - 4;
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
    let extents = take(2);
    // Each must take some room in the table: it says how many there can be.
    need(extents < 2 || offsetSize + lengthSize > 0);
    for (; extents > 0; extents--) {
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

/** Overwrite what is found. @returns {Promise<{ bytes: Uint8Array, found: boolean, unsigned: boolean }>} `unsigned`: the credentials are gone, too */
async function scrubbed(bytes, kind) {
  let found = false;
  // New chunks in place of others: [from, end, bytes].
  const cuts = [];
  const signed = [];
  // The same stretch can be named again and again.
  let room = 4 * bytes.length + 2 * MOST;
  const partsOf = (parts) => {
    need((room -= parts.reduce((sum, [from, end]) => sum + end - from, 0)) >= 0);
    // One block can stand in several parts, and what we look for across them.
    return joined(parts.map(([from, end]) => bytes.subarray(from, end)));
  };
  for (const block of await BLOCKS[kind](bytes)) {
    const { scrub, parts, data, chunk, pack, seal } = block;
    if (!scrub) {
      signed.push(block);
      continue;
    }
    const content = data?.slice() ?? partsOf(parts);
    if (!scrub(content)) continue;
    found = true;
    if (chunk) {
      cuts.push([...chunk, await pack(content)]);
      continue;
    }
    let at = 0;
    for (const [from, end] of parts) {
      bytes.set(content.subarray(at, at + end - from), from);
      at += end - from;
    }
    seal?.(bytes);
  }
  // Their signature is for the photo as it was: they would call the new one forged.
  const unsigned = signed.length > 0 && (found || signed.some(({ parts }) => credentialsTell(partsOf(parts))));
  if (unsigned) for (const { wipe, chunk, name } of signed) {
    if (chunk) cuts.push([...chunk, new Uint8Array()]);
    for (const [from, end] of wipe) bytes.fill(0, from, end);
    if (name) for (let i = 0; i < name[1].length; i++) bytes[name[0] + i] = name[1].charCodeAt(i);
  }
  if (!cuts.length) return { bytes, found: found || unsigned, unsigned };
  const pieces = [];
  let done = 0;
  for (const [from, end, by] of cuts.sort(([a], [b]) => a - b)) {
    pieces.push(bytes.subarray(done, from), by);
    done = end;
  }
  return { bytes: joined([...pieces, bytes.subarray(done)]), found: true, unsigned };
}

/** Whether a place is anywhere in the file, as far as one can tell without its structure: also in a film behind the photo. */
function looksPlaced(bytes) {
  const text = latin(bytes);
  if (tellsPlace(text) || iptcTells(bytes, text) || notesTell(bytes, text)) return true;
  const copy = bytes.slice();
  if (placesInText(copy)) return true;
  for (let at = -1; (at = text.indexOf(EXIF, at + 1)) >= 0; ) {
    const rest = copy.subarray(at + EXIF.length);
    if (isTiff(rest) && tiff(rest)) return true;
  }
  return false;
}

/** As `withoutPlace`, but with an error (`Unreadable`) for what cannot be read. */
export async function placeTakenOut(original, kind) {
  const { bytes, found, unsigned } = await scrubbed(original.slice(), kind);
  need(!(await scrubbed(bytes.slice(), kind)).found && !looksPlaced(bytes));
  return found ? { place: 'removed', bytes, unsigned } : { place: 'none' };
}

/**
 * The photo without its place.
 * @param {Uint8Array} original it is not changed
 * @param {string} kind a key of BLOCKS
 * @returns {Promise<{ place: 'none' } | { place: 'removed', bytes: Uint8Array, unsigned: boolean } | { place: 'unsure' }>}
 *   'unsure': it could not be read, or there may be one still; `unsigned`: its Content Credentials are gone, too
 */
export const withoutPlace = (original, kind) => placeTakenOut(original, kind).catch(() => ({ place: 'unsure' }));
