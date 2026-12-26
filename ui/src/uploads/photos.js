// SPDX-License-Identifier: MPL-2.0

// What the bytes of a picture say, before it is uploaded: whether it is one
// that a text can show (the types of the server, attachments/media.rs), and
// whether a photo says where it was taken (place.js).
import { latin } from './bytes.js';
import { checkedPlace } from './checkPlace.js';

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

/** 'heic' and so on for a photo that no text can show, but that can hold a place. Else as `imageKind`. */
function photoKind(head) {
  const text = latin(head);
  if (/^(II\*\0|MM\0\*)/.test(text)) return 'tiff';
  if (text.startsWith('\0\0\0\x0cJXL ')) return 'jxl';
  return imageKind(head) ?? (/^[^]{4}ftyp(hei[cxms]|hev[cxms]|mif[12]|msf1)/.test(text) ? 'heic' : null);
}
/** A video: MP4 and QuickTime by their brand, WebM, and AVI. (`crx`: a raw photo; `M4A`, `M4B`: only sound.) */
const isVideo = (head) => /^([^]{4}ftyp(?!crx |M4[AB] )|\x1aEß£|RIFF[^]{4}AVI )/.test(latin(head));
/** What says it is a picture that can hold a place, by its type or as a raw photo by its name. Enough to ask, not to know. */
const mayBePhoto = ({ type, name }) => /^image\/(?!svg|bmp|x-ms-bmp|x-icon|vnd\.microsoft\.icon)/.test(type) || /\.(cr3|crw|raf|rw2|orf|x3f|mrw|3fr|iiq|jp2|jxr)$/i.test(name);

/** @typedef {'none'|'removed'|'unsure'|'unchecked'} Place 'unsure': it may still be there; 'unchecked': a video, where nobody looked */
/**
 * The file as it may be uploaded without a question: a photo without the place
 * where it was taken. The picture in it is not touched.
 * @param {File} file
 * @param {AbortSignal} [signal]
 * @returns {Promise<{ file: File, place: Place, unsigned?: boolean }>} `unsigned`: its Content Credentials are gone, too
 */
export async function withoutItsPlace(file, signal) {
  const head = await read(file.slice(0, 512));
  const kind = photoKind(head);
  if (!kind) return { file, place: isVideo(head) ? 'unchecked' : mayBePhoto(file) ? 'unsure' : 'none' };
  const { place, bytes, unsigned } = await checkedPlace(() => read(file), kind, signal);
  return { file: bytes ? new File([bytes], file.name, { type: file.type, lastModified: file.lastModified }) : file, place, unsigned };
}

/** Longer sides than this are of no use on a screen. */
export const LONG_SIDE = 2560;
const LARGE = 3 * 2 ** 20;

/** Whether a copy for the screen (`smallerCopy`) can be made: of a photo, or of a PNG that does not move and is larger than a screen. */
export async function canShrink(file, kind) {
  if (kind !== 'png') return kind === 'jpeg';
  const head = await read(file.slice(0, 4096));
  const view = new DataView(head.buffer);
  return head.length > 24 && Math.max(view.getUint32(16), view.getUint32(20)) > LONG_SIDE && !latin(head).includes('acTL');
}
export const isLarge = (file) => file.size > LARGE;

/** A copy with sides of at most LONG_SIDE, upright, and nothing in it but the picture. What can be transparent stays it. @returns {Promise<File>} */
export async function smallerCopy(file, kind) {
  const picture = await createImageBitmap(file, { imageOrientation: 'from-image' });
  const scale = Math.min(1, LONG_SIDE / Math.max(picture.width, picture.height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(picture.width * scale);
  canvas.height = Math.round(picture.height * scale);
  canvas.getContext('2d').drawImage(picture, 0, 0, canvas.width, canvas.height);
  picture.close();
  const type = `image/${kind}`;
  const blob = await new Promise((done) => canvas.toBlob(done, type, 0.85));
  if (blob?.type !== type) throw new Error('The browser could not make a copy of this photo.');
  return new File([blob], file.name, { type });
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
