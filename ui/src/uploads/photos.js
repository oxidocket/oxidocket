// SPDX-License-Identifier: MPL-2.0

// What the bytes of a picture say, before it is uploaded: whether it is one
// that a text can show (the types of the server, attachments/media.rs), and
// whether a photo says where it was taken.

const latin = (bytes) => new TextDecoder('latin1').decode(bytes);
const read = async (blob) => new Uint8Array(await new Response(blob).arrayBuffer());

/** 'png' and so on for an image that a text can show, else null. @param {Uint8Array} head the first bytes */
export function imageKind(head) {
  const text = latin(head);
  if (text.startsWith('\u2030PNG\r\n\x1a\n')) return 'png';
  if (text.startsWith('ÿØÿ')) return 'jpeg';
  if (/^GIF8[79]a/.test(text)) return 'gif';
  if (/^RIFF[^]{4}WEBP/.test(text)) return 'webp';
  const size = new DataView(head.buffer, head.byteOffset).byteLength > 3 ? new DataView(head.buffer, head.byteOffset).getUint32(0) : 0;
  if (text.slice(4, 8) !== 'ftyp') return null;
  const brands = text.slice(8, size).match(/[^]{4}/g) ?? [];
  return brands.some((brand, i) => i !== 1 && /^avi[fs]$/.test(brand)) ? 'avif' : null;
}
/** @param {Blob} file */
export const kindOfFile = async (file) => imageKind(await read(file.slice(0, 512)));

const GPS = 0x8825;
/** Whether the photo holds the place where it was taken, in its Exif data or its XMP text. */
export function hasPlace(bytes) {
  const text = latin(bytes);
  if (/exif:GPSLatitude/.test(text)) return true;
  for (let at = text.search(/Exif\0\0|eXIf|EXIF/); at >= 0 && at < text.length; ) {
    const tiff = text.slice(at, at + 24).search(/II\*\0|MM\0\*/);
    if (tiff >= 0 && placeInTiff(bytes.subarray(at + tiff))) return true;
    const next = text.slice(at + 4).search(/Exif\0\0|eXIf|EXIF/);
    if (next < 0) return false;
    at += 4 + next;
  }
  return false;
}

/** Whether the first directory of a TIFF block has a pointer to a GPS one with something in it. */
function placeInTiff(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const little = bytes[0] === 0x49;
  try {
    const start = view.getUint32(4, little);
    const count = view.getUint16(start, little);
    for (let i = 0; i < count; i++) {
      const entry = start + 2 + 12 * i;
      if (view.getUint16(entry, little) === GPS) return view.getUint16(view.getUint32(entry + 8, little), little) > 0;
    }
  } catch {
    /* cut off: nothing to find */
  }
  return false;
}

/** Longer sides than this are of no use on a screen. */
export const LONG_SIDE = 2560;
const LARGE = 3 * 2 ** 20;

/** What people may want to know of a photo before others see it, or null. @returns {Promise<{ place: boolean, large: boolean }|null>} */
export async function aboutPhoto(file, kind) {
  const place = hasPlace(await read(file));
  // Only a JPEG is a photo for sure, and one picture: the others can be animated or a drawing.
  const large = kind === 'jpeg' && file.size > LARGE;
  return place || large ? { place, large } : null;
}

/** A copy of a photo with sides of at most LONG_SIDE, upright, and nothing in it but the picture. @returns {Promise<File>} */
export async function smallerCopy(file) {
  const picture = await createImageBitmap(file, { imageOrientation: 'from-image' });
  const scale = Math.min(1, LONG_SIDE / Math.max(picture.width, picture.height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(picture.width * scale);
  canvas.height = Math.round(picture.height * scale);
  canvas.getContext('2d').drawImage(picture, 0, 0, canvas.width, canvas.height);
  picture.close();
  const blob = await new Promise((done) => canvas.toBlob(done, 'image/jpeg', 0.85));
  if (!blob) throw new Error('The browser could not make a copy of this photo.');
  return new File([blob], file.name, { type: 'image/jpeg' });
}

/** A picture written into an address (`data:image/png;base64,…`) as a file, or null if a text could not show it. */
export function fileFromData(address, name) {
  const [, coded, data] = /^data:[^,]*?(;base64)?,([^]*)$/i.exec(address) ?? [];
  if (data === undefined) return null;
  let text;
  try {
    text = coded ? atob(decodeURIComponent(data).replace(/\s/g, '')) : decodeURIComponent(data);
  } catch {
    return null;
  }
  const bytes = Uint8Array.from(text, (c) => c.charCodeAt(0));
  const kind = imageKind(bytes.subarray(0, 512));
  return kind && new File([bytes], `${name}.${kind === 'jpeg' ? 'jpg' : kind}`, { type: `image/${kind}` });
}
