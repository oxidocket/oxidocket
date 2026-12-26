// SPDX-License-Identifier: MPL-2.0

// What files a paste or a drop brings, from another app or a web page.
import { contentUrl } from '../lib/attachments.js';
import { fileFromData } from './photos.js';

const parse = (html) => new DOMParser().parseFromString(html, 'text/html');

/**
 * The files to take from a paste. Office programs add a picture of what was
 * copied: then the text is meant. A browser adds the address of a copied
 * picture: then the picture is.
 */
export function pastedFiles(data) {
  const files = [...(data?.files ?? [])];
  const html = files.length ? data.getData('text/html') : '';
  if (!html) return files;
  const { body } = parse(html);
  return body.textContent.trim() || body.querySelectorAll('img').length !== 1 || body.querySelector('table') ? [] : files;
}

/** Whether something dragged is files, as far as the browser says before the drop. */
export const holdsFiles = (data) => !!data?.types && [...data.types].includes('Files');

/**
 * Pasted HTML with its pictures as files of ours. Those written into it are
 * taken; those on the disk of a person or in another tab cannot be reached.
 * @param {string} html @param {(file: File, kind: string) => string} take gets a picture, returns its id
 * @returns {{ html: string, lost: number }}
 */
export function takePictures(html, take) {
  if (!/<img/i.test(html)) return { html, lost: 0 };
  const doc = parse(html);
  let lost = 0;
  for (const img of doc.querySelectorAll('img')) {
    const src = img.getAttribute('src') ?? '';
    if (!/^(?:data|blob|file|cid|webkit-fake-url|x-apple[\w-]*):/i.test(src)) continue;
    const file = fileFromData(src, img.alt.trim().slice(0, 80) || 'Picture');
    if (file) img.setAttribute('src', contentUrl(take(file, /\/(\w+)$/.exec(file.type)[1])));
    else {
      img.remove();
      lost++;
    }
  }
  return { html: doc.documentElement.outerHTML, lost };
}
