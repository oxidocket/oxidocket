// SPDX-License-Identifier: MPL-2.0

// Content Credentials (C2PA): who made a photo and how, with a signature. They
// can name the place, as Exif in JSON or in a small copy of the photo. One
// word less and the signature is wrong, so they go as a whole or stay.
import { latin, viewOf } from './bytes.js';
import { tellsPlace } from './placeText.js';

/** The id of their box in HEIC, AVIF and films. */
export const CREDENTIALS_ID = '\xd8\xfe\xc3\xd6\x1b\x0e\x48\x3c\x92\x97\x58\x28\x87\x7e\xc4\x81';
/** Whether a JUMBF box holds them. Other things can be in one, too. @param {Uint8Array} box from its length on */
export const areCredentials = (box) => latin(box.subarray(4, 20)).replace(/^jumb[^]{4}jumd/, '') === 'c2pa';

/** Names without a prefix, as schema.org has them. */
const WORDS = /gps|latitude|longitude|location|address(?:Locality|Region|Country)|streetAddress|country|province|"city"|dcity/i;
/** Boxes that only say what the next one is, or are random on purpose. */
const SILENT = new Set(['jumd', 'bfdb', 'c2sh', 'free']);

/** Whether they may name a place. What is packed or not known may. @param {Uint8Array} bytes boxes in boxes */
export function credentialsTell(bytes) {
  const view = viewOf(bytes);
  for (let at = 0; at < bytes.length; ) {
    if (at + 8 > bytes.length) return true;
    const size = view.getUint32(at) || bytes.length - at;
    const type = latin(bytes.subarray(at + 4, at + 8));
    if (size < 8 || at + size > bytes.length) return true;
    if (type === 'jumb') {
      at += 8;
      continue;
    }
    if (!SILENT.has(type)) {
      const text = latin(bytes.subarray(at + 8, at + size));
      const isText = type === 'json' || type === 'cbor';
      // A picture with data of its own is not read any further.
      if (isText ? WORDS.test(text) : type !== 'bidb' || /Exif\0\0|ns\.adobe\.com\/xap/.test(text)) return true;
      if (tellsPlace(text)) return true;
    }
    at += size;
  }
  return false;
}
