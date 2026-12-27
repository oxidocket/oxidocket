// SPDX-License-Identifier: MPL-2.0

// Files of a project as texts name them: `/api/v1/attachments/<id>/content`
// in an image or a link, and `ref=<id>` in a `::file` line.
import { BASE } from './api.js';

const UUID = '[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}';
const NAMED = new RegExp(`(/api/v1/attachments/|\\bref=)(${UUID})`, 'gi');

export const contentUrl = (id) => `${BASE}/attachments/${id}/content`;

/** The file an address of ours names, or null. */
export const fileIdIn = (address) => new RegExp(`^/api/v1/attachments/(${UUID})(?:/|$)`, 'i').exec(address ?? '')?.[1].toLowerCase() ?? null;

/** What the screen adds to the card of a file: none of it is the author's text. */
export const ADDED_TO_FILES = '.md-file-type, .md-file-size, .md-file-view';

/** An id for a file that has none yet. (`crypto.randomUUID` is missing on plain HTTP.) */
export function newFileId() {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  return [...b].map((n) => n.toString(16).padStart(2, '0')).join('').replace(/^(.{8})(.{4})(.{4})(.{4})/, '$1-$2-$3-$4-');
}

/** The ids of the files that a text names, each once. */
export const fileIds = (text) => [...new Set([...text.matchAll(NAMED)].map((m) => m[2].toLowerCase()))];

/** `text` with other ids for some of its files. @param {Map<string, string>} ids */
export const replaceIds = (text, ids) => (ids.size ? text.replace(NAMED, (all, before, id) => (ids.has(id.toLowerCase()) ? before + ids.get(id.toLowerCase()) : all)) : text);

const BLANK = /^[ \t\r]*$/;
const FIGURE = /^ {0,3}:::figure(?:\{[^{}]*\})?[ \t\r]*$/;
const CLOSE = /^ {0,3}:::[ \t\r]*$/;

/**
 * `text` without some of its files: they are still on their way, or never
 * arrived. The caption of a figure stays, as a text of its own. Whatever
 * someone made of the text around an id, the id itself is never left.
 */
export function withoutFiles(text, ids) {
  const some = ids.join('|');
  if (!some || !new RegExp(some, 'i').test(text)) return text;
  const has = new RegExp(some, 'i');
  const inline = new RegExp(`!?\\[(?:\\\\.|[^\\\\[\\]])*\\]\\(<?[^()\\s<>]*(?:${some})[^()\\s<>]*>?(?:[ \\t]+"(?:\\\\.|[^\\\\"])*")?\\)`, 'gi');
  const bare = new RegExp(`(?:/api/v1/attachments/)?(?:${some})(?:/content)?`, 'gi');
  const lines = text.split('\n');
  const out = [];
  /** Leave out a line, with one of the blank lines around it. */
  let gap = false;
  const push = (line) => {
    if (gap && BLANK.test(line) && (!out.length || BLANK.test(out.at(-1)))) return;
    gap = false;
    out.push(line);
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!has.test(line)) {
      push(line);
      continue;
    }
    if (/^ {0,3}::file\[/.test(line)) {
      gap = true;
      continue;
    }
    const rest = line.replace(inline, '').replace(bare, '');
    if (!BLANK.test(rest)) {
      push(rest);
      continue;
    }
    gap = true;
    if (!out.length || !FIGURE.test(out.at(-1))) continue;
    // The image of a figure: its fences go, too.
    let end = i + 1;
    while (end < lines.length && !/^ {0,3}::/.test(lines[end])) end++;
    if (end < lines.length && CLOSE.test(lines[end])) {
      out.pop();
      lines.splice(end, 1);
    }
  }
  const said = out.join('\n');
  // Nothing after the last file: what came before it ends as the text did.
  return gap && !/\n\s*$/.test(text) ? said.replace(/\s+$/, '') : said;
}

/**
 * The new ids of the files of a page that moved to another project, by the old
 * ones. Null when that is not all that changed between `base` and `now`: then
 * people have to look at it.
 */
export function movedFiles(base, now) {
  const [before, after] = [base, now].map((text) => [...text.matchAll(NAMED)].map((m) => m[2].toLowerCase()));
  const shape = (text) => text.replace(NAMED, '$1');
  if (base === now || shape(base) !== shape(now)) return null;
  const ids = new Map();
  for (const [i, id] of before.entries()) {
    if (ids.has(id) && ids.get(id) !== after[i]) return null;
    ids.set(id, after[i]);
  }
  return ids;
}

/** A file's name for the header of its upload (RFC 8187). */
export const disposition = (name) => `attachment; filename*=UTF-8''${encodeURIComponent(name.toWellFormed?.() ?? name.replace(/[\ud800-\udfff]/g, '\ufffd')).replace(/['()*!]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`)}`;

/** "6.2 MB": as the limits are set, 1 MB is 1024 × 1024 bytes. */
export function sizeText(bytes) {
  if (bytes < 1024) return `${bytes} ${bytes === 1 ? 'byte' : 'bytes'}`;
  const unit = bytes < 2 ** 20 ? 1 : bytes < 2 ** 30 ? 2 : 3;
  const n = bytes / 1024 ** unit;
  return `${n >= 10 || unit === 1 ? Math.round(n) : Math.round(n * 10) / 10} ${['KB', 'MB', 'GB'][unit - 1]}`;
}
