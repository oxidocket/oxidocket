// SPDX-License-Identifier: MPL-2.0
import { deflateSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';
import { latin } from './bytes.js';
import { expectLinear } from '../lib/testing.js';
import { Unreadable } from './bytes.js';
import { placeTakenOut, withoutPlace } from './place.js';
import { crc32, inflated, MOST } from './pngChunks.js';
import { adobeNote, be, box, bytes, chunk, credentials, credentialsBox, directory, exif, flirData, flirOrders, flirPlace, flirSegments, goPro, gpmf, gpsAt, inSegments, jpeg, kodak, nikon, panasonic, png, samsung, samsungEnd, segment, uuid, wideBox, withGps, withNote, XMP } from './testFiles.js';
import { testPhotos } from './testPhotos.js';

const kindOf = (name) => ({ clearWebp: 'webp', clearPng: 'png' })[name] ?? name;
const PLACE = /Quillhaven|Lantern|Fernland|12,34|12\/1,34/;
/** The degrees and minutes of the latitude, as Exif has them. */
const LATITUDE = '\x0c\0\0\0\x01\0\0\0\x22\0\0\0';

/** The chunks of a PNG: type and data. */
function chunksOf(file) {
  const view = new DataView(file.buffer, file.byteOffset);
  const out = [];
  for (let at = 8; at < file.length; at += 12 + view.getUint32(at)) {
    const end = at + 8 + view.getUint32(at);
    const [type, data] = [latin(file.subarray(at + 4, at + 8)), file.subarray(at + 8, end)];
    expect(view.getUint32(end)).toBe(crc32(file.subarray(at + 4, end)));
    out.push([type, data]);
  }
  return out;
}


describe('a photo as other programs write it', () => {
  it.each(Object.keys(testPhotos()))('%s: loses the place, and nothing else', async (name) => {
    const photo = testPhotos()[name];
    const before = photo.slice();
    const { place, bytes: after } = await withoutPlace(photo, kindOf(name));
    expect(place).toBe('removed');
    expect(photo).toEqual(before);
    const text = latin(after);
    expect(latin(before)).toContain('Ada Quill');
    expect(text).toContain('Ada Quill');
    expect(text).not.toMatch(PLACE);
    expect(text).not.toContain(LATITUDE);
    expect(await withoutPlace(after, kindOf(name))).toEqual({ place: 'none' });
    if (kindOf(name) !== 'png') return expect(after).toHaveLength(before.length);
    // The packed copies of the data still name who made it, in chunks as before.
    const kinds = (file) => chunksOf(file).map(([type, data]) => `${type} ${/t/.test(type) || type === 'zTXt' ? latin(data).split('\0')[0] : ''}`).filter((k) => !/exif:GPS(?!Version)|Iptc4xmpCore:Location/.test(k));
    expect(kinds(after)).toEqual(kinds(before));
    let names = 0;
    // The picture, its palette, colors and transparency.
    const kept = (file) => chunksOf(file).filter(([type]) => !/^(eXIf|tEXt|zTXt|iTXt)$/.test(type));
    expect(kept(after)).toEqual(kept(before));
    for (const [type, data] of chunksOf(after)) if (type === 'zTXt') {
      const hex = latin(await inflated(data.subarray(data.indexOf(0) + 2))).replace(/\s/g, '');
      expect(hex).not.toMatch(/5175696c6c686176656e|4c616e7465726e/i);
      if (/416461205175696c6c/i.test(hex)) names++;
    }
    expect(names).toBe(3);
  });
  it('keeps how it is turned, and who made it', async () => {
    const { bytes: after } = await withoutPlace(bytes(jpeg(segment('\xe1', `Exif\0\0${withGps()}`))), 'jpeg');
    expect(latin(after)).toContain(`${be(1, 2)}${be(0x0112, 2)}${be(3, 2)}${be(1)}\0\x06\0\0${be(0)}`);
  });
});

describe('Exif', () => {
  const photo = (tiff) => withoutPlace(bytes(jpeg(segment('\xe1', `Exif\0\0${tiff}`))), 'jpeg');
  it('has none without GPS data, or with only its version and time', async () => {
    expect((await photo(exif([[0x0112, 3, 1, '\0\x06']]))).place).toBe('none');
    expect((await photo(exif([[0x8825, 4, 1, 26]], be(0, 2)))).place).toBe('none');
    expect((await photo(exif([[0x8825, 4, 1, 26]], `${be(1, 2)}${be(0, 2)}${be(1, 2)}${be(4)}\x02\x03\0\0${be(0)}`))).place).toBe('none');
  });
  it('may have nonsense behind its first directory, as cameras write it', async () => {
    expect((await photo(withGps(0x99999999))).place).toBe('removed');
    // It names itself.
    expect((await photo(withGps(8))).place).toBe('removed');
  });
  it.each([
    ['cut off', withGps().slice(0, 20)],
    ['GPS data larger than the file', exif([[0x8825, 4, 1, 26]], be(0xffff, 2))],
    ['no header', 'not Exif'],
    ['GPS data that lies over the rest', withGps().replace(be(56), be(12))],
  ])('is not trusted: %s', async (_, tiff) => expect((await photo(tiff)).place).toBe('unsure'));
});

describe('XMP', () => {
  const said = async (text) => {
    const { place, bytes: after } = await withoutPlace(bytes(jpeg(segment('\xe1', XMP + text))), 'jpeg');
    return place === 'removed' ? latin(after).split(XMP)[1].slice(0, text.length).replace(/ +/g, ' ') : place;
  };
  it('loses places by any prefix, as attributes and elements', async () => {
    expect(await said('<a x:City="A" b:Title="City" geo:lat=\'1\'/>')).toBe('<a b:Title="City" />');
    expect(await said('<r><e:LocationShown><f:Bag><f:li e:City="A" e:Name="B">C</f:li></f:Bag></e:LocationShown><t:x>y</t:x></r>')).toBe('<r> <t:x>y</t:x></r>');
    expect(await said('<a drone-dji:GpsLatitude="+1.2" drone-dji:Model="X"/>')).toBe('<a drone-dji:Model="X"/>');
  });
  it('has none in empty fields, in times and in other text', async () => {
    expect(await said('<a x:City="" exif:GPSVersionID="2.3" exif:GPSTimeStamp="x"><x:City/><x:State> </x:State>City of glass</a>')).toBe('none');
  });
  it('is not trusted when it breaks off, or is in another encoding', async () => {
    expect(await said('<x:City>A')).toBe('unsure');
    expect(await said('\xfe\xff\0<\0x\0:\0C')).toBe('unsure');
  });
  it('is found across the parts of a long one', async () => {
    const part = (offset, text) => segment('\xe1', `http://ns.adobe.com/xmp/extension/\0${'A'.repeat(32)}${be(99)}${be(offset)}${text}`);
    const { place, bytes: after } = await withoutPlace(bytes(jpeg(part(10, 'y>Quillhaven</x:City>'), part(0, '<a><x:Cit'))), 'jpeg');
    expect(place).toBe('removed');
    expect(latin(after)).not.toContain('Quillhaven');
    expect(latin(after)).toContain('<a>');
  });
  it('is found in a GIF', async () => {
    const gif = `GIF89a…!\xff\x0bXMP DataXMP<a x:City="Quillhaven"/>\x01\xff\xfe\xfd\0;`.replace('…', '\0');
    const { place, bytes: after } = await withoutPlace(bytes(gif), 'gif');
    expect([place, after.length, PLACE.test(latin(after))]).toEqual(['removed', gif.length, false]);
    expect((await withoutPlace(bytes('GIF89a\0;'), 'gif')).place).toBe('none');
  });
});

describe('text in a PNG', () => {
  const place = async (...chunks) => (await withoutPlace(png(...chunks), 'png')).place;
  const packed = (text) => latinOf(deflateSync(Buffer.from(text, 'latin1')));
  const latinOf = (data) => Buffer.from(data).toString('latin1');
  it('is searched when it is packed, too', async () => {
    const xmp = '<a x:City="Quillhaven"/>';
    expect(await place(chunk('iTXt', `XML:com.adobe.xmp\0\0\0\0\0${xmp}`))).toBe('removed');
    expect(await place(chunk('iTXt', `XML:com.adobe.xmp\0\x01\0\0\0${packed(xmp)}`))).toBe('removed');
    expect(await place(chunk('zTXt', `Raw profile type APP1\0\0${packed(`\nAPP1\n  24\n${Buffer.from(xmp).toString('hex')}\n`)}`))).toBe('removed');
    expect(await place(chunk('tEXt', 'exif:GPSLatitude\x001/1'))).toBe('removed');
    expect(await place(chunk('tEXt', 'Comment\0City of glass'))).toBe('none');
    expect(await place(chunk('zTXt', 'Comment\0\0nonsense'))).toBe('unsure');
  });
});

describe('what cannot be read', () => {
  it('is never passed over', async () => {
    const film = jpeg() + `${be(20)}ftypmp42\0\0\0\0mp42${be(30)}moov\xa9xyz\0\0\0\0+12.3456-098.7654/`;
    expect((await withoutPlace(bytes(film), 'jpeg')).place).toBe('unsure');
    expect((await withoutPlace(bytes(jpeg() + film.slice(jpeg().length, jpeg().length + 24)), 'jpeg')).place).toBe('none');
    // A picture inside of something that has no name here.
    expect((await withoutPlace(bytes(jpeg(segment('\xe5', `??Exif\0\0${withGps()}`))), 'jpeg')).place).toBe('unsure');
    expect((await withoutPlace(bytes('\xff\xd8\xff\xe1\xff\xff'), 'jpeg')).place).toBe('unsure');
    const { heic } = testPhotos();
    for (const cut of [100, 300, 700, heic.length - 5]) expect((await withoutPlace(heic.slice(0, cut), 'heic')).place).toBe('unsure');
  });
  it('is no reason to ask when the photo is whole', async () => {
    expect((await withoutPlace(bytes(jpeg()), 'jpeg')).place).toBe('none');
    // The second picture, for what is near and far, says it as well.
    const two = await withoutPlace(bytes(jpeg() + jpeg(segment('\xe1', `Exif\0\0${withGps()}`))), 'jpeg');
    expect(two.place).toBe('removed');
  });
  it('holds for any damage: no error, and no place left without a word', async () => {
    let random = 7;
    const next = (n) => (random = (random * 1103515245 + 12345) % 2 ** 31) % n;
    for (const [name, photo] of Object.entries(testPhotos())) {
      for (let i = 0; i < 150; i++) {
        const broken = photo.slice(0, next(3) ? photo.length : next(photo.length));
        for (let k = next(4); k >= 0; k--) broken[next(broken.length)] = next(256);
        // Any other error would be ours.
        await placeTakenOut(broken, kindOf(name)).catch((e) => expect(e).toBeInstanceOf(Unreadable));
        const { place, bytes: after } = await withoutPlace(broken, kindOf(name));
        expect(['none', 'removed', 'unsure']).toContain(place);
        if (place === 'removed') expect((await withoutPlace(after, kindOf(name))).place).toBe('none');
      }
    }
  }, 60_000);
});

/** What is left of a photo that loses its place, as text. An error, if it cannot be read. */
async function left(photo, kind) {
  const { place, bytes: after, unsigned } = await placeTakenOut(typeof photo === 'string' ? bytes(photo) : photo, kind);
  expect(place).toBe('removed');
  return { text: Buffer.from(after).toString('latin1'), unsigned };
}
const placeOf = async (photo, kind) => (await withoutPlace(typeof photo === 'string' ? bytes(photo) : photo, kind)).place;
const CITY = '<a x:City="Quillhaven" y:Name="Ada"/>';
const IPTC_CITY = `\x1c\x02\x50${be(3, 2)}Ada\x1c\x02\x5a${be(10, 2)}Quillhaven`;

describe('every way to a place in Exif', () => {
  const photo = (tiff) => jpeg(segment('\xe1', `Exif\0\0${tiff}`));
  const VALUE = `${be(5, 2)}${be(1)}`;
  it.each([
    ['a directory of its parts', exif([[0x014a, 4, 1, 26]], directory([[0x8825, 4, 1, 44]]) + gpsAt(44))],
    ['one of many parts', exif([[0x014a, 4, 2, 26]], be(0) + be(34) + directory([[0x8825, 4, 1, 52]]) + gpsAt(52))],
    ['the next directory', exif([[0x0112, 3, 1, '\0\x06']], directory([[0x8825, 4, 1, 44]]) + gpsAt(44), 26)],
    ['the Exif directory', exif([[0x8769, 4, 1, 26]], directory([[0x8825, 4, 1, 44]]) + gpsAt(44))],
  ])('%s', async (_, tiff) => {
    const { text } = await left(photo(tiff), 'jpeg');
    expect(text).not.toContain(be(0x8825, 2));
    // Nothing of the GPS data is left: not its entries, and not what they name.
    expect(tiff).toContain(gpsAt(0).slice(0, 10));
    expect(text).not.toContain(`${be(2, 2)}${VALUE}`);
    expect(text).not.toContain(`${be(12)}${be(1)}`);
  });
  it('IPTC and XMP inside of it', async () => {
    const inside = (tag, data) => photo(exif([[tag, 7, data.length, 26]], data));
    expect((await left(inside(0x83bb, IPTC_CITY), 'jpeg')).text).toMatch(/^(?!.*Quillhaven).*Ada/s);
    expect((await left(inside(0x02bc, CITY), 'jpeg')).text).toMatch(/^(?!.*Quillhaven).*Ada/s);
  });
  it('is asked about in a map, whose picture is the place', async () => {
    expect(await placeOf(exif([[33922, 12, 0, 0]]), 'tiff')).toBe('unsure');
  });
});

describe('the blocks of Photoshop', () => {
  const block = (id, data) => `8BIM${be(id, 2)}\0\0${be(data.length)}${data}${data.length % 2 ? '\0' : ''}`;
  const photo = (...blocks) => jpeg(segment('\xed', `Photoshop 3.0\0${blocks.join('')}`));
  it.each([['Exif', 0x0422], ['more Exif', 0x0423]])('%s', async (_, id) => {
    const { text } = await left(photo(block(1, 'odd'), block(id, withGps())), 'jpeg');
    expect(text).not.toContain(`${be(12)}${be(1)}`);
    expect(text).toContain(be(0x0112, 2));
  });
  it('XMP and IPTC', async () => {
    expect((await left(photo(block(0x0424, CITY)), 'jpeg')).text).toMatch(/^(?!.*Quillhaven).*Ada/s);
    expect((await left(photo(block(0x0404, IPTC_CITY)), 'jpeg')).text).toMatch(/^(?!.*Quillhaven).*Ada/s);
  });
  it('IPTC with a long size', async () => {
    const long = (tag, data) => `\x1c\x02${tag}${be(0x8004, 2)}${be(data.length)}${data}`;
    expect((await left(photo(block(0x0404, long('\x50', 'Ada') + long('\x5a', 'Quillhaven') + long('\x74', 'free'))), 'jpeg')).text).toMatch(/^(?!.*Quillhaven).*Ada.*free/s);
    expect(await placeOf(photo(block(0x0404, `\x1c\x02\x5a${be(0x8002, 2)}ab`)), 'jpeg')).toBe('unsure');
  });
});

describe('boxes', () => {
  const HEIC = box('ftyp', 'heic\0\0\0\0mif1heic');
  const entry = (id, kind, wide) => box('infe', `${wide ? '\x03' : '\x02'}\0\0\0${be(id, wide ? 4 : 2)}\0\0${kind}\0`);
  /** @param {Array<{ id: number, kind: string, parts: [number, number][] }>} items `parts`: where from, and how long */
  const meta = ({ id, kind, parts }, { wide = false, method = 0, idat = '' } = {}) =>
    box('meta', `\0\0\0\0${box('iinf', `\0\0\0\0${be(1, 2)}${entry(id, kind, wide)}`)}${box('iloc', `${wide ? '\x02' : '\x01'}\0\0\0\x44\0${be(1, wide ? 4 : 2)}${be(id, wide ? 4 : 2)}${be(method, 2)}\0\0${be(parts.length, 2)}${parts.map(([from, size]) => be(from) + be(size)).join('')}`)}${idat && box('idat', idat)}`);
  const ITEM = be(0) + withGps();
  const isClean = ({ text }) => {
    expect(text).toContain(be(0x0112, 2));
    expect(text).not.toContain(be(0x8825, 2));
    expect(text).not.toContain(`${be(12)}${be(1)}`);
  };
  it('hold it inside of the table, also in parts', async () => {
    isClean(await left(HEIC + meta({ id: 1, kind: 'Exif', parts: [[0, ITEM.length]] }, { method: 1, idat: ITEM }), 'heic'));
    // The end comes first in the file.
    const parts = [[ITEM.length - 40, 40], [0, ITEM.length - 40]];
    isClean(await left(HEIC + meta({ id: 1, kind: 'Exif', parts }, { method: 1, idat: ITEM.slice(40) + ITEM.slice(0, 40) }), 'heic'));
  });
  it('have long ids, and lengths of 64 bits', async () => {
    const table = (at) => meta({ id: 70_000, kind: 'Exif', parts: [[at, ITEM.length]] }, { wide: true });
    isClean(await left(HEIC + table(HEIC.length + table(0).length + 16) + wideBox('mdat', ITEM), 'heic'));
  });
  it('hold XMP that begins as in a JPEG', async () => {
    const file = (text) => bytes(box('ftyp', 'jxl ') + box('xml ', XMP + text));
    expect(await placeOf(file('<dc:creator>Ada Quill</dc:creator>'), 'jxl')).toBe('none');
    expect(await placeOf(file('<photoshop:City>Quillhaven</photoshop:City>'), 'jxl')).toBe('removed');
  });
  it('hold XMP under an id, and in a box of its own', async () => {
    expect((await left(HEIC + box('uuid', uuid('be7acfcb-97a9-42e8-9c71-999491e3afac') + CITY), 'heic')).text).toMatch(/^(?!.*Quillhaven).*Ada/s);
    expect((await left(box('JXL ', '\r\n\x87\n') + wideBox('xml ', CITY), 'jxl')).text).toMatch(/^(?!.*Quillhaven).*Ada/s);
  });
  it.each(['Exif', 'xml ', 'jumb'])('are asked about when they are packed: %s', async (type) => {
    expect(await placeOf(box('JXL ', '\r\n\x87\n') + box('brob', `${type}packed`), 'jxl')).toBe('unsure');
    expect(await placeOf(box('JXL ', '\r\n\x87\n') + box('brob', 'abcdpacked'), 'jxl')).toBe('none');
  });
});

describe('Content Credentials', () => {
  const GPS = '{"@context":{},"exif:GPSLatitude":"48,8.25N"}';
  const HEIC = box('ftyp', 'heic\0\0\0\0mif1heic');
  const pieces = (store) => (store.match(/[^]{1,255}/g) ?? []).map((p) => be(p.length, 1) + p).join('');
  const FILES = {
    jpeg: (store) => jpeg(...inSegments(store, 100)),
    png: (store) => png(chunk('tEXt', 'Author\0Ada'), chunk('caBX', store), chunk('tEXt', 'Title\0Tea')),
    webp: (store) => `RIFF${be(0)}WEBPC2PA${[...be(store.length)].reverse().join('')}${store}${store.length % 2 ? '\0' : ''}`,
    gif: (store) => `GIF89a\0!\xff\x0bC2PA_GIF\x01\0\0${pieces(store)}\0;`,
    heic: (store) => HEIC + credentialsBox(store) + box('mdat', 'abc'),
    avif: (store) => HEIC + credentialsBox(store) + box('mdat', 'abc'),
    jxl: (store) => box('JXL ', '\r\n\x87\n') + store + box('jxlc', 'abc'),
  };
  it.each(Object.keys(FILES))('%s: go as a whole when they name a place, and are no longer found', async (kind) => {
    const before = FILES[kind](credentials(GPS));
    const { text, unsigned } = await left(before, kind);
    expect(unsigned).toBe(true);
    expect(text).not.toMatch(/GPSLatitude|48,8|jumb|c2pa/i);
    if (kind === 'png') expect(chunksOf(bytes(text)).map(([type, data]) => type + latin(data))).toEqual(['tEXtAuthor\0Ada', 'tEXtTitle\0Tea', 'IEND']);
    else expect(text).toHaveLength(before.length);
    if (kind === 'jpeg') expect(text.endsWith(jpeg().slice(2))).toBe(true);
    if (/heic|avif/.test(kind)) expect(text.endsWith(box('mdat', 'abc'))).toBe(true);
  });
  it.each(Object.keys(FILES))('%s: stay when they name none', async (kind) => {
    expect(await placeOf(FILES[kind](credentials('{"dc:creator":"Ada Quill","label":"adobe.crypto.addresses"}')), kind)).toBe('none');
  });
  it.each(Object.keys(FILES))('%s: are asked about when nobody knows where they are', async (kind) => {
    const photo = FILES[kind](credentials(GPS));
    const [from, to] = { jpeg: ['JP\x02', 'XX\x02'], gif: ['C2PA_GIF', 'C3PA_GIF'], webp: ['C2PA', 'C3PA'], png: ['caBX', 'caCX'], jxl: ['jumb', 'jamb'] }[kind] ?? ['\xd8\xfe\xc3', '\xd8\xfe\xc4'];
    const text = typeof photo === 'string' ? photo : Buffer.from(photo).toString('latin1');
    expect(await placeOf(text.replaceAll(from, to), kind)).toBe('unsure');
  });
  it('go with a place that stands elsewhere: they are signed for the photo as it was', async () => {
    const { text, unsigned } = await left(jpeg(segment('\xe1', `Exif\0\0${withGps()}`), ...inSegments(credentials('{"dc:creator":"Ada"}'))), 'jpeg');
    expect([unsigned, text.includes('c2pa')]).toEqual([true, false]);
    expect((await left(jpeg(segment('\xe1', `Exif\0\0${withGps()}`)), 'jpeg')).unsigned).toBe(false);
  });
  it.each([
    ['a field of CBOR', credentials('\xa1\x70exif:GPSLatitude\x68' + '48,8.25N', 'cbor')],
    ['an address', credentials('{"@type":"Place","addressCountry":"Fernland"}')],
    ['a small photo with data of its own', credentials(`\xff\xd8\xff\xe1\0\x10Exif\0\0`, 'bidb')],
    ['what is packed', credentials('??', 'brob')],
    ['what breaks off', `${credentials('{}')}abc`],
  ])('may name one in %s', async (_, store) => expect((await left(FILES.png(store), 'png')).unsigned).toBe(true));
  it('are asked about in a TIFF, where they cannot be cut out', async () => {
    const photo = (...entries) => exif([...entries, [0xcd41, 7, 0, 0]]);
    expect(await placeOf(photo(), 'tiff')).toBe('none');
    const store = credentials(GPS);
    expect(await placeOf(exif([[0xcd41, 7, store.length, 26]], store), 'tiff')).toBe('unsure');
    expect(await placeOf(exif([[0x8825, 4, 1, 38], [0xcd41, 7, 0, 0]], gpsAt(38)), 'tiff')).toBe('unsure');
  });
  it('are found in segments out of order', async () => {
    const { text } = await left(jpeg(...inSegments(credentials(GPS), 100).reverse()), 'jpeg');
    expect(text).not.toMatch(/GPSLatitude|jumb|c2pa/);
  });
  it('are not taken for others that JPEG keeps in the same kind of box', async () => {
    const other = (said) => jpeg(segment('\xeb', `JP\0\x01${be(1)}${box('jumb', box('jumd', 'other') + box('json', said))}`));
    expect(await placeOf(other('{"country":"Fernland"}'), 'jpeg')).toBe('none');
    // Those cannot be cut out, but what they say is seen.
    expect(await placeOf(other('{"photoshop:City":"Quillhaven"}'), 'jpeg')).toBe('unsure');
    expect(await placeOf(other('{"photoshop:City":""}'), 'jpeg')).toBe('none');
  });
});

describe('what cameras write in their own ways', () => {
  const inJpeg = (data) => jpeg(segment('\xe1', `Exif\0\0${data}`));
  /** What came of it, and the text: a place must go, and other notes must stay. */
  const look = async (text, kind = 'jpeg') => {
    const { place, bytes: after } = await withoutPlace(bytes(text), kind);
    if (after) expect(after).toHaveLength(text.length);
    return [place, after && latin(after)];
  };
  const HEADS = { Panasonic: 'Panasonic\0\0\0', Leica: 'LEICA\0\0\0', 'newer Leica': 'LEICA CAMERA AG\0\x01\0' };
  it.each(Object.entries(HEADS))('%s: country, city and landmark', async (_, head) => {
    const [place, after] = await look(inJpeg(panasonic({ 0x25: 'F54 serial', 0x67: 'Lantern Row', 0x69: 'Fernland', 0x6b: 'Fernshire', 0x6d: 'Quillhaven', 0x6f: 'Lantern Church', 0x80: 'Quillhaven' }, head)));
    expect(place).toBe('removed');
    expect(after).not.toMatch(/Fern|Quillhaven|Lantern/);
    expect(after).toContain('F54 serial');
    // Each of them alone, too.
    for (const tag of [0x67, 0x69, 0x6b, 0x6d, 0x6f, 0x80]) expect((await look(inJpeg(panasonic({ 0x25: 'F54 serial', [tag]: 'Quillhaven' }, head))))[0]).toBe('removed');
  });
  it.each(['png', 'webp', 'heic', 'tiff'])('also in the Exif of %s', async (kind) => {
    const data = panasonic({ 0x6d: 'Quillhaven' });
    const file = {
      png: () => String.fromCharCode(...png(chunk('eXIf', data))),
      webp: () => `RIFF${String.fromCharCode(data.length + 12, 0, 0, 0)}WEBPEXIF${String.fromCharCode(data.length, 0, 0, 0)}${data}`,
      heic: () => box('ftyp', 'heic') + box('jxlc', '') + box('Exif', be(0) + data),
      tiff: () => data,
    }[kind]();
    const { place, bytes: after } = await withoutPlace(bytes(file), kind === 'heic' ? 'jxl' : kind);
    expect([place, !after || latin(after).includes('Quillhaven')]).toEqual(['removed', false]);
  });
  it('are no reason to ask when they name no place', async () => {
    const serial = { 0x25: 'F54 serial' };
    for (const none of [serial, { ...serial, 0x6d: '---' }, { ...serial, 0x6d: '--------' }, { ...serial, 0x6d: '\0\0\0\0\0\0' }]) expect((await look(inJpeg(panasonic(none))))[0]).toBe('none');
    for (const none of [nikon('\0\0\0', ''), samsung(''), kodak(''), withNote(() => 'Unknown maker 1234'), withNote(() => 'OLYMPUS\0II\x03\0\xff\xff')]) expect((await look(inJpeg(none)))[0]).toBe('none');
    for (const none of [...flirSegments(flirData('')), goPro(gpmf('SHUT', 'f', 4, '\x3c\0\0\0')), goPro(gpmf('GPS5', 'l', 20, '\0'.repeat(20)))]) expect((await look(jpeg(none)))[0]).toBe('none');
    expect((await look(jpeg() + samsungEnd('000')))[0]).toBe('none');
    expect((await look(inJpeg(samsung('', 44, 'Unknown number 1'.repeat(20)))))[0]).toBe('none');
  });
  it('have an order of bytes of their own', async () => {
    const [place, after] = await look(inJpeg(panasonic({ 0x25: 'F54 serial', 0x6d: 'Quillhaven' }, undefined, 0, flirOrders.little)));
    expect([place, after?.includes('Quillhaven'), after?.includes('F54')]).toEqual(['removed', false, true]);
  });
  it('are asked about when a place is longer than any: each entry could name all of the file', async () => {
    const note = (size) => withNote((at) => `Panasonic\0\0\0${directory([[0x6d, 2, size, at + 30]])}${'Quillhaven'.padEnd(size, '\0')}`);
    expect([(await look(inJpeg(note(4000))))[0], (await look(inJpeg(note(5000))))[0]]).toEqual(['removed', 'unsure']);
    const record = (size) => jpeg(...flirSegments(`FFF\0${'test'.padEnd(16, '\0')}${be(100)}${be(64)}${be(1)}`.padEnd(64, '\0') + `\0\x2b${'\0'.repeat(10)}${be(96)}${be(size)}`.padEnd(32, '\0') + flirPlace.padEnd(size, '\0')));
    expect([(await look(record(4000)))[0], (await look(record(5000)))[0]]).toEqual(['removed', 'unsure']);
  });
  it('are asked about when another program moved them', async () => {
    expect((await look(inJpeg(panasonic({ 0x25: 'F54 serial', 0x6d: 'Quillhaven' }, undefined, 5000))))[0]).toBe('unsure');
    expect((await look(inJpeg(nikon('FRN', 'Lantern Church').replace(be(72) + be(26), be(72) + be(5000)))))[0]).toBe('unsure');
    // The values are in the notes, but others than the entries mean.
    expect((await look(inJpeg(panasonic({ 0x25: 'F54 serial', 0x6d: 'Quillhaven' }, undefined, -32))))[0]).toBe('unsure');
  });
  it('Nikon: the country and the name of the place', async () => {
    const [place, after] = await look(inJpeg(nikon('FRN', 'Lantern Church')));
    expect([place, /FRN|Lantern/.test(after)]).toEqual(['removed', false]);
    expect((await look(inJpeg(nikon('FRN', ''))))[0]).toBe('removed');
    expect((await look(inJpeg(nikon('\0\0\0', 'Lantern Church'))))[0]).toBe('removed');
  });
  it('Samsung: the name of the place, from where its place is counted', async () => {
    // Behind it there is more, so that both could be right.
    for (const at of [0, 44]) for (const behind of ['', 'Unknown number 1'.repeat(20)]) {
      const [place, after] = await look(inJpeg(samsung('Quillhaven', at, behind)));
      expect([place, after?.includes('Quillhaven'), after?.includes('0100')]).toEqual(['removed', false, true]);
    }
  });
  it('Samsung: asked about when nobody can tell from where it is counted', async () => {
    expect((await look(inJpeg(samsung('', 100, 'Unknown number 1'.repeat(20)))))[0]).toBe('unsure');
  });
  it('Samsung: also the other name', async () => {
    expect((await look(inJpeg(samsung('Quillhaven', 0, '', 0x31))))[0]).toBe('removed');
  });
  it('in what Adobe keeps in a DNG, with how far they were moved', async () => {
    // As they stood in the file of the camera: the values are counted from there.
    const note = (make) => make.slice(44);
    const ofPanasonic = note(panasonic({ 0x25: 'F54 serial', 0x6d: 'Quillhaven' }));
    for (const [file, stays] of [
      [adobeNote(ofPanasonic, 44), 'F54 serial'],
      [adobeNote(ofPanasonic, 44, `${be(1)}12345678`), 'F54 serial'],
      [adobeNote(note(nikon('FRN', 'Quillhaven')), 44), 'Nikon'],
      [adobeNote(note(samsung('Quillhaven', 44)), 44), '0100'],
    ]) {
      const [place, after] = await look(file, 'tiff');
      expect([place, after?.includes('Quillhaven'), after?.includes(stays)]).toEqual(['removed', false, true]);
    }
    expect((await look(adobeNote(note(panasonic({ 0x25: 'F54 serial' })), 44), 'tiff'))[0]).toBe('none');
    expect((await look(exif([[0xc634, 7, 20, 26]], 'PENTAX \0'.padEnd(20, 'x')), 'tiff'))[0]).toBe('none');
    // It breaks off, or it is Kodak's.
    expect((await look(adobeNote(note(nikon('FRN', 'Quillhaven')), 44).replace('Test\0\0\0\x03', 'Test\0\x01\0\x03'), 'tiff'))[0]).toBe('unsure');
    expect((await look(adobeNote(ofPanasonic, 44).replace('Test', 'Koda'), 'tiff'))[0]).toBe('unsure');
  });
  it('are asked about when a DNG has all of the file of the camera in it, packed', async () => {
    expect((await look(exif([[0xc68c, 7, 20, 26]], 'x'.repeat(20)), 'tiff'))[0]).toBe('unsure');
    // Its name alone is no reason.
    expect((await look(exif([[0xc68b, 7, 20, 26]], 'IMG_0001.NEF'.padEnd(20, '\0')), 'tiff'))[0]).toBe('none');
  });
  it('are never read or cleared outside of what they are', async () => {
    const reads = (text) => placeTakenOut(bytes(text), 'jpeg');
    // Nikon's value begins in the directory that names it.
    await expect(reads(inJpeg(nikon('FRN', 'Lantern Church').replace(be(72) + be(26), be(72) + be(10))))).rejects.toThrow(Unreadable);
    // Panasonic's value stands behind the notes, where other data may be.
    const photo = inJpeg(panasonic({ 0x25: 'F54 serial', 0x6d: 'Quillhaven' }));
    const size = 12 + 2 + 24 + 4 + 64;
    expect(photo).toContain(be(7, 2) + be(size));
    await expect(reads(photo.replace(be(7, 2) + be(size), be(7, 2) + be(size - 32)))).rejects.toThrow(Unreadable);
    // FLIR: more records than there are, a record that is too short, one that breaks off, and other data.
    const heat = flirData(flirPlace);
    const at = 64 + 32 + 16;
    for (const wrong of [heat.replace(be(64) + be(2), be(64) + be(90)), heat.slice(0, at) + be(24) + heat.slice(at + 4), heat.slice(0, at) + be(960) + heat.slice(at + 4), `X${heat.slice(1)}`, 'FFF\0'])
      await expect(reads(jpeg(...flirSegments(wrong)))).rejects.toThrow(Unreadable);
    // GoPro: a record that breaks off, and one without a name.
    for (const wrong of [`SHUTl\x14${be(9, 2)}abcd`, `GPS5l\x14${be(9, 2)}${'Quillhaven Lantern 7'}`, `\x01\x02ab${'c\x01\0\x04'}abcd`]) await expect(reads(jpeg(goPro(wrong)))).rejects.toThrow(Unreadable);
  });
  it('are searched for only so often: each beginning can count all that follows as its own', async () => {
    const marks = (n) => look(jpeg() + 'LEICA\0\0\0\x03\x84'.repeat(n));
    expect([(await marks(1500))[0], (await marks(2500))[0]]).toEqual(['none', 'unsure']);
  });
  it('Kodak: the text with the degrees', async () => {
    const [place, after] = await look(inJpeg(kodak('N 12 34 E 5 6')));
    expect([place, after?.includes('12 34')]).toEqual(['removed', false]);
  });
  it.each(Object.keys(flirOrders))('FLIR: where the camera was, in %s order', async (order) => {
    const data = flirData(flirPlace, flirOrders[order]);
    for (const size of [1e4, 150]) {
      const [place, after] = await look(jpeg(...flirSegments(data, size)));
      expect([place, after.includes('\x11\x48\x40'), after.includes('serial')]).toEqual(['removed', false, true]);
    }
    // By their numbers.
    const [place] = await look(jpeg(...flirSegments(data, 150).reverse()));
    expect(place).toBe('removed');
  });
  it('FLIR: with no checksum for what is empty now, and the others as they were', async () => {
    const entry = (data, n) => data.slice(64 + 32 * n, 96 + 32 * n);
    // Bytes 28 to 31 of an entry.
    const data = flirData(flirPlace);
    const n = [0, 1].find((i) => entry(data, i).startsWith('\0\x2b'));
    const sealed = [0, 1].reduce((d, i) => d.slice(0, 92 + 32 * i) + '\x12\x34\x56\x78' + d.slice(96 + 32 * i), data);
    const [place, after] = await look(jpeg(...flirSegments(sealed)));
    expect(place).toBe('removed');
    const left = after.slice(after.indexOf('FFF\0'));
    expect([0, 1].map((i) => entry(left, i).slice(28))).toEqual([0, 1].map((i) => (i === n ? '\0\0\0\0' : '\x12\x34\x56\x78')));
  });
  it('FLIR: asked about when the records cannot be read', async () => {
    expect((await look(jpeg(...flirSegments(flirData(flirPlace).slice(0, 200)))))[0]).toBe('unsure');
    expect((await look(jpeg(...flirSegments(`FFF\0${'\0'.repeat(200)}`))))[0]).toBe('unsure');
    // One of two segments is missing, or stands where nobody looks for it.
    expect((await look(jpeg(flirSegments(flirData(flirPlace), 130)[1])))[0]).toBe('unsure');
    for (const gps of [flirPlace, be(1) + flirPlace.slice(4)]) expect((await look(jpeg(segment('\xe5', flirData(gps)))))[0]).toBe('unsure');
  });
  it('GoPro: each record with places, and no other', async () => {
    for (const name of ['GPS5', 'GPS9', 'GPRI', 'GLPI']) {
      const [place, after] = await look(jpeg(goPro(gpmf('SHUT', 'f', 4, 'abcd'), gpmf(name, 'l', 20, 'Quillhaven Lantern 7'), gpmf('ISOG', 'f', 4, 'efgh'))));
      expect([place, after?.includes('Quillhaven'), /abcd.*efgh/s.test(after)]).toEqual(['removed', false, true]);
    }
    // In the film behind a photo.
    expect((await look(jpeg() + box('mdat', gpmf('GPS5', 'l', 20, 'Quillhaven Lantern 7'))))[0]).toBe('unsure');
  });
  it('a Samsung phone: the country of its network, behind the photo', async () => {
    const [place, after] = await look(jpeg() + samsungEnd('262'));
    expect([place, after?.includes('MCC_Data000'), after?.endsWith('SEFT')]).toEqual(['removed', true, true]);
  });
  it('that also in a HEIC, where it has a box, and asked about where nobody looks for it', async () => {
    const heic = box('ftyp', 'heic') + box('mdat', 'picture');
    const [place, after] = await look(heic + box('sefd', samsungEnd('262')), 'heic');
    expect([place, after?.includes('MCC_Data000'), after?.includes('262')]).toEqual(['removed', true, false]);
    expect((await look(heic + box('sefd', samsungEnd('000')), 'heic'))[0]).toBe('none');
    const inPng = (code) => String.fromCharCode(...png()) + samsungEnd(code);
    expect([(await look(inPng('262'), 'png'))[0], (await look(inPng('000'), 'png'))[0]]).toEqual(['unsure', 'none']);
  });
  it('IPTC behind a photo, where some programs put it, is asked about', async () => {
    expect((await look(`${jpeg()}\x1c\x02\x5a\0\x0aQuillhaven`))[0]).toBe('unsure');
    // It ends elsewhere than it says: no IPTC.
    expect((await look(`${jpeg()}\x1c\x02\x5a\0\x05Quillhaven`))[0]).toBe('none');
    expect((await look(`${jpeg()}\x1c\x02\x50\0\x09Ada Quill`))[0]).toBe('none');
  });
});

describe('text in Content Credentials outside of them', () => {
  it('is asked about when it names a place in CBOR', async () => {
    // The length comes first: in one byte with the type, or in a byte of its own after `x`.
    const cbor = (name) => (name.length < 24 ? String.fromCharCode(0x60 + name.length) : `x${String.fromCharCode(name.length)}`) + name;
    for (const name of ['exif:GPSLatitude', 'photoshop:City', 'Iptc4xmpExt:LocationCreated'])
      expect(await withoutPlace(bytes(`${jpeg()}\xa1${cbor(name)}\x6aQuillhaven`), 'jpeg')).toEqual({ place: 'unsure' });
    // A long name.
    expect(await withoutPlace(bytes(`${jpeg()}\xa1${cbor('AVERYLONGPREFIX:GPSLatitude')}\x6aQuillhaven`), 'jpeg')).toEqual({ place: 'unsure' });
    // The same letters in XMP: an m would say 13 here, as many as the rest up to `Location` has.
    expect(await withoutPlace(bytes(jpeg(segment('\xe1', `${XMP}<Iptc4xmpExt:LocationCreated/>`))), 'jpeg')).toEqual({ place: 'none' });
    for (const name of ['photoshop:Credit', 'dc:description']) expect(await withoutPlace(bytes(`${jpeg()}\xa1${cbor(name)}\x6aQuillhaven`), 'jpeg')).toEqual({ place: 'none' });
  });
});

describe('a film behind a photo', () => {
  const film = (moov, data = 'abc') => box('ftyp', 'mp42\0\0\0\0mp42') + box('mdat', data) + box('moov', moov);
  it('is asked about when it says a place', async () => {
    for (const place of [box('\xa9xyz', `${be(18, 2)}\x15\xc7+12.3456-098.7654/`), box('loci', `${be(0)}\x15\xc7Lantern Row\0\0${be(1)}`), 'com.apple.quicktime.location.ISO6709', credentialsBox(credentials('{"exif:GPSLatitude":"48,8.25N"}'))]) {
      expect(await placeOf(jpeg() + film(box('udta', place)), 'jpeg')).toBe('unsure');
      expect(await placeOf(box('ftyp', 'heic\0\0\0\0mif1heic') + box('mpvd', film(box('udta', place))), 'heic')).toBe('unsure');
    }
    expect(await placeOf(jpeg() + film(box('udta', 'abc')), 'jpeg')).toBe('none');
  });
  // The same data each time, in which every few hundred bytes look like a picture.
  const data = () => {
    let x = 5;
    const noise = new Uint8Array(3e5).map(() => (x = (x * 1103515245 + 12345) % 2 ** 31) >> 16);
    for (let at = 100; at < noise.length - 3; at += 300) noise.set([0xff, 0xd8, 0xff], at);
    return Buffer.from(noise).toString('latin1');
  };
  it('is no reason to ask when its data looks like a picture by chance', async () => {
    const photo = jpeg() + film('', data());
    expect(await placeOf(photo, 'jpeg')).toBe('none');
    // Cut off, or behind a note of its maker.
    expect(await placeOf(photo.slice(0, -5000), 'jpeg')).toBe('none');
    expect(await placeOf(jpeg() + `\0\0\x30\x0a${data()}`, 'jpeg')).toBe('none');
  });
  it('does not hide a picture after it, or before', async () => {
    const second = jpeg(segment('\xe1', `Exif\0\0${withGps()}`));
    for (const photo of [jpeg() + film('') + second, jpeg() + second + film('', data()), `${jpeg()}\0\0\0${second}`]) expect((await left(photo, 'jpeg')).text).not.toContain(be(0x8825, 2));
    // One that is broken is asked about behind another, whatever is in it. Elsewhere one can still see Exif.
    const broken = jpeg(segment('\xed', 'Photoshop 3.0\x008BIM')).replace('\xff\xda', '\0\xda');
    expect(await placeOf(jpeg() + broken, 'jpeg')).toBe('unsure');
    expect(await placeOf(`${jpeg()}\0${second.replace('\xff\xda', '\0\xda')}`, 'jpeg')).toBe('unsure');
    expect(await placeOf(jpeg() + second.replace('\xff\xda', '\0\xda'), 'jpeg')).toBe('unsure');
  });
});

describe('a photo made to keep the check busy', () => {
  const said = (text) => png(chunk('tEXt', `Comment\0${text}`));
  it.each([
    ['tags that do not end', 'png', (n) => said('<a:City '.repeat(n)), 4000],
    ['rows of <', 'png', (n) => said(`<a:City>${'<'.repeat(n)}</a:City>`), 20_000],
    ['tags in tags', 'png', (n) => said(`${'<a:City>'.repeat(n)}${'</a:City>'.repeat(n)}`), 4000],
    ['quotes that do not end', 'png', (n) => said(' a:City="'.repeat(n)), 20_000],
    ['names with much space', 'png', (n) => said(` a:City${' '.repeat(n)}`), 50_000],
    ['names in quotes', 'png', (n) => said('"a:City":'.repeat(n)), 20_000],
    ['marks of Exif', 'jpeg', (n) => bytes(jpeg() + 'Exif\0\0'.repeat(n)), 10_000],
    ['beginnings of Exif', 'jpeg', (n) => bytes(jpeg() + `Exif\0\0${exif([])}`.repeat(n)), 10_000],
    ['beginnings of pictures', 'jpeg', (n) => bytes(jpeg() + '\xff\xd8\xff'.repeat(n)), 20_000],
    ['many parts of long XMP', 'jpeg', (n) => bytes(jpeg(...Array(n).fill(segment('\xe1', `http://ns.adobe.com/xmp/extension/\0${'A'.repeat(32)}${be(9)}${be(0)}ab`)))), 3000],
    ['the same data again and again', 'tiff', (n) => bytes(exif(Array(n / 8).fill([0x02bc, 7, n * 8, 6 + 1.5 * n + 8]), ' '.repeat(n * 8))), 4000],
    ['notes of a camera that all say the same', 'png', (n) => png(chunk('eXIf', withNote(() => `Panasonic\0\0\0${directory(Array(n).fill([0x6d, 2, 4000, 60 + 12 * n]))}${'\0'.repeat(20 * n)}`))), 2500],
    ['beginnings of notes', 'jpeg', (n) => bytes(jpeg() + 'LEICA\0\0\0\0\x01'.repeat(n)), 10_000],
    ['records of FLIR that all say the same', 'jpeg', (n) => bytes(jpeg(...flirSegments(`FFF\0${'test'.padEnd(16, '\0')}${be(100)}${be(64)}${be(n)}`.padEnd(64, '\0') + `\0\x2b${'\0'.repeat(10)}${be(64)}${be(4000)}`.padEnd(32, '\0').repeat(n + 125), 60_000))), 2000],
    ['countries of networks', 'jpeg', (n) => bytes(jpeg() + samsungEnd('262').slice(0, 19).repeat(n)), 5000],
    ['names without an end', 'jpeg', (n) => bytes(jpeg() + `${'w'.repeat(40)}:lat`.repeat(n)), 5000],
    ['items without size', 'heic', (n) => bytes(box('ftyp', 'heic\0\0\0\0mif1heic') + box('meta', `\0\0\0\0${box('iinf', `\0\0\0\0${be(1, 2)}${box('infe', `\x02\0\0\0${be(1, 2)}\0\0Exif\0`)}`)}${box('iloc', `\0\0\0\0\0\0${be(n, 2)}${`\0\x02\0\0${be(65_535, 2)}`.repeat(n)}`)}`)), 2000],
  ])('%s', async (_, kind, make, n) => {
    await expectLinear(make, (photo) => withoutPlace(photo, kind), n);
  }, 60_000);
  it('has more parts than any photo', async () => {
    const parts = (n) => jpeg(segment('\xe5', '').repeat(n));
    expect(await placeOf(parts(40_000), 'jpeg')).toBe('none');
    expect(await placeOf(parts(50_001), 'jpeg')).toBe('unsure');
  });
  it('unpacks no more than there can be, in one chunk or in many', async () => {
    const zeros = (n) => chunk('zTXt', `Comment\0\0${Buffer.from(deflateSync(Buffer.alloc(n))).toString('latin1')}`);
    expect(await placeOf(png(zeros(MOST)), 'png')).toBe('none');
    expect(await placeOf(png(zeros(MOST + 1)), 'png')).toBe('unsure');
    expect(await placeOf(png(zeros(MOST - 9), zeros(10)), 'png')).toBe('unsure');
  });
});
