// SPDX-License-Identifier: MPL-2.0
import { deflateSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';
import { latin } from './bytes.js';
import { withoutPlace } from './place.js';
import { crc32, inflated } from './pngChunks.js';
import { testPhotos } from './testPhotos.js';

const bytes = (text) => Uint8Array.from(text, (c) => c.charCodeAt(0));
const be = (n, size = 4) => Array.from({ length: size }, (_, i) => String.fromCharCode(Math.floor(n / 256 ** (size - 1 - i)) % 256)).join('');
const kindOf = (name) => ({ clearWebp: 'webp', clearPng: 'png' })[name] ?? name;
const PLACE = /Quillhaven|Lantern|Fernland|12,34|12\/1,34/;
/** The degrees and minutes of the latitude, as Exif has them. */
const LATITUDE = '\x0c\0\0\0\x01\0\0\0\x22\0\0\0';

const chunk = (type, data) => be(data.length) + type + data + be(crc32(bytes(type + data)));
const png = (...chunks) => bytes(`\x89PNG\r\n\x1a\n${chunks.join('')}${chunk('IEND', '')}`);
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

const segment = (marker, data) => `\xff${marker}${be(data.length + 2, 2)}${data}`;
const jpeg = (...segments) => `\xff\xd8${segments.join('')}${segment('\xda', '\0')}abc\xff\0d\xff\xd0e\xff\xd9`;
const XMP = 'http://ns.adobe.com/xap/1.0/\0';
/** Exif with entries of `[tag, type, count, value]`, big endian. */
const exif = (entries, behind = '', next = 0) => `MM\0*${be(8)}${be(entries.length, 2)}${entries.map(([tag, type, count, value]) => be(tag, 2) + be(type, 2) + be(count) + (typeof value === 'string' ? value.padEnd(4, '\0') : be(value))).join('')}${be(next)}${behind}`;
const GPS = `${be(1, 2)}${be(2, 2)}${be(5, 2)}${be(1)}${be(56)}${be(0)}${be(12)}${be(1)}`;
const withGps = (next) => exif([[0x0112, 3, 1, '\0\x06'], [0x8825, 4, 1, 38], [0xc4a5, 1, 1, '\x07']].slice(0, 2), GPS, next);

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
        const { place, bytes: after } = await withoutPlace(broken, kindOf(name));
        expect(['none', 'removed', 'unsure']).toContain(place);
        if (place === 'removed') expect((await withoutPlace(after, kindOf(name))).place).toBe('none');
      }
    }
  }, 60_000);
});
