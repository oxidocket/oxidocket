// SPDX-License-Identifier: MPL-2.0
import { describe, expect, it } from 'vitest';
import { aboutPhoto, fileFromData, hasPlace, imageKind, kindOfFile } from './photos.js';

const bytes = (text) => Uint8Array.from(text, (c) => c.charCodeAt(0));

it.each([
  ['\x89PNG\r\n\x1a\nrest', 'png'],
  ['\xff\xd8\xff\xe0', 'jpeg'],
  ['GIF89a', 'gif'],
  ['RIFF\0\0\0\0WEBPVP8 ', 'webp'],
  ['RIFF\0\0\0\0WAVE', null],
  ['\0\0\0\x1cftypavif\0\0\0\0mif1', 'avif'],
  ['\0\0\0\x18ftypmif1\0\0\0\0avif', 'avif'],
  ['\0\0\0\x10ftypmif1\0\0\0\0avif', null],
  ['\0\0\0\x18ftypheic\0\0\0\0mif1', null],
  ['<svg xmlns="http://www.w3.org/2000/svg"/>', null],
  ['', null],
])('knows an image as the server does: %j', (text, kind) => {
  expect(imageKind(bytes(text))).toBe(kind);
});

/** Exif data with a directory of `tags`; a GPS one points to a directory with `gps` entries. */
function exif(tags, gps = 1, little = true) {
  const out = new DataView(new ArrayBuffer(200));
  const put = (at, text) => [...text].forEach((c, i) => out.setUint8(at + i, c.charCodeAt(0)));
  put(0, `\xff\xd8\xff\xe1\0\x90Exif\0\0${little ? 'II*\0' : 'MM\0*'}`);
  const tiff = 12;
  out.setUint32(tiff + 4, 8, little);
  out.setUint16(tiff + 8, tags.length, little);
  tags.forEach((tag, i) => {
    out.setUint16(tiff + 10 + 12 * i, tag, little);
    out.setUint32(tiff + 18 + 12 * i, 100, little);
  });
  out.setUint16(tiff + 100, gps, little);
  return new Uint8Array(out.buffer);
}

describe('the place in a photo', () => {
  it('is found in either byte order, and in XMP', () => {
    expect(hasPlace(exif([0x010f, 0x8825]))).toBe(true);
    expect(hasPlace(exif([0x8825], 1, false))).toBe(true);
    expect(hasPlace(bytes('…<rdf:Description exif:GPSLatitude="1,2N"/>'))).toBe(true);
  });
  it('is not there without a directory for it, in an empty one or in broken data', () => {
    expect(hasPlace(exif([0x010f]))).toBe(false);
    expect(hasPlace(exif([0x8825], 0))).toBe(false);
    expect(hasPlace(exif([0x8825]).slice(0, 26))).toBe(false);
    expect(hasPlace(bytes('Exif\0\0Exif\0\0II*\0\xff\xff\xff\xff'))).toBe(false);
  });
  it('is worth a word, and so is a large photo', async () => {
    const file = (part) => new File([part], 'a.jpg');
    expect(await kindOfFile(file(exif([])))).toBe('jpeg');
    expect(await aboutPhoto(file(exif([0x8825])), 'jpeg')).toEqual({ place: true, large: false });
    expect(await aboutPhoto(file(exif([])), 'jpeg')).toBeNull();
    expect(await aboutPhoto(file(new Uint8Array(4 * 2 ** 20)), 'jpeg')).toEqual({ place: false, large: true });
    expect(await aboutPhoto(file(new Uint8Array(4 * 2 ** 20)), 'png')).toBeNull();
  });
});

describe('a picture in an address', () => {
  it('becomes a file', async () => {
    const file = fileFromData(`data:image/png;base64,${btoa('\x89PNG\r\n\x1a\nabc')}`, 'Picture');
    expect([file.name, file.type, file.size]).toEqual(['Picture.png', 'image/png', 11]);
    expect(fileFromData('data:image/gif,GIF89a%01', 'x').name).toBe('x.gif');
  });
  it.each(['data:image/svg+xml,<svg/>', 'data:text/html;base64,PGI+', 'data:image/png;base64,%%%', 'https://x.io/a.png', 'data:'])('is left out if no text could show it: %s', (address) => {
    expect(fileFromData(address, 'x')).toBeNull();
  });
});
