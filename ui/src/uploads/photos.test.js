// SPDX-License-Identifier: MPL-2.0
import { describe, expect, it } from 'vitest';
import { canShrink, fileFromData, imageKind, isLarge, withoutItsPlace } from './photos.js';
import { testPhotos } from './testPhotos.js';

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

describe('a photo before it is uploaded', () => {
  const file = (parts, name = 'garden.jpg', type = 'image/jpeg') => new File([parts], name, { type, lastModified: 5 });
  it.each(['jpeg', 'heic', 'avif', 'webp', 'png'])('is without its place, and otherwise the same: %s', async (kind) => {
    const photo = file(testPhotos()[kind], 'garden.x', `image/${kind}`);
    const { file: sent, place } = await withoutItsPlace(photo);
    expect(place).toBe('removed');
    expect([sent.name, sent.type, sent.lastModified]).toEqual(['garden.x', `image/${kind}`, 5]);
    expect((await withoutItsPlace(sent)).place).toBe('none');
  });
  it('is asked about when nobody can tell, and a video is not checked', async () => {
    const place = async (text, name = 'x', type = '') => (await withoutItsPlace(file(bytes(text), name, type))).place;
    expect(await place('\xff\xd8\xff\xe1\xff\xff', 'a.jpg')).toBe('unsure');
    expect(await place('something', 'a.jp2', 'image/jp2')).toBe('unsure');
    expect(await place('\0\0\0\x18ftypcrx \0\0\0\0crx isom', 'IMG_1.CR3')).toBe('unsure');
    expect(await place('\0\0\0\x14ftypqt  \0\0\0\0qt  ', 'a.mov')).toBe('unchecked');
    expect(await place('\x1a\x45\xdf\xa3', 'a.webm')).toBe('unchecked');
    for (const other of [['%PDF-1.7', 'a.pdf'], ['<svg/>', 'a.svg', 'image/svg+xml'], ['BM', 'a.bmp', 'image/bmp'], ['\0\0\0\x14ftypM4A \0\0\0\0', 'a.m4a'], ['', 'empty']]) expect(await place(...other)).toBe('none');
  });
  it('can be made smaller if it is a photo, or a large still PNG', async () => {
    const png = (width, more = '') => file(bytes(`\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0${String.fromCharCode(width >> 8, width & 255)}\0\0\0\x05\x08\x06\0\0\0${more}`));
    expect(await canShrink(file(bytes('')), 'jpeg')).toBe(true);
    expect(await canShrink(png(3000), 'png')).toBe(true);
    expect(await canShrink(png(800), 'png')).toBe(false);
    expect(await canShrink(png(3000, 'acTL'), 'png')).toBe(false);
    expect(await canShrink(file(bytes('')), 'gif')).toBe(false);
    expect([isLarge({ size: 4 * 2 ** 20 }), isLarge({ size: 2 ** 20 })]).toEqual([true, false]);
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
