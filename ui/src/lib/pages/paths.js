// SPDX-License-Identifier: MPL-2.0

// The addresses of pages, as the server builds and reads them
// (crates/oxidocket/src/pages/paths.rs). Both are tested with
// crates/oxidocket/tests/fixtures/page_paths.json.
//
//   <base>/<slug>/<slug>/<slug>-<short id>   changes with the slugs in it
//   /p/<short id>                            never changes
//
// A base is what the pages belong to: `{ project: 'OXI' }` or, for a personal
// space, `{ space: 'ada' }`.

const MAX_SLUG = 80;
/** Levels of a tree: a top-level page is the first. */
export const MAX_DEPTH = 20;
const SHORT_ID = /^(?=.*\d)[2-9a-hjkmnp-z]{8}$/;
const NOT_IN_SLUG = /[^\p{L}\p{N}\p{Mn}\p{Mc}]+/u;

/** @typedef {{ project: string, space?: undefined } | { space: string, project?: undefined }} Base */

export const isShortId = (s) => typeof s === 'string' && SHORT_ID.test(s);

// The unreserved characters stay as they are, all others are encoded.
const encodeSegment = (s) => encodeURIComponent(s).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);

/** @param {Base} base */
export const basePath = (base) => (base.space ? `/u/${encodeSegment(base.space)}` : `/projects/${encodeSegment(base.project)}/pages`);

/** @returns {Base} what a page (as the API returns it) belongs to */
export const baseOf = (page) => (page.space ? { space: page.space.name } : { project: page.project.key });

/** @param {Base} base @param {string[]} slugs from the top level down to the page itself @param {string} shortId */
export const buildPath = (base, slugs, shortId) => `${basePath(base)}/${slugs.map(encodeSegment).join('/')}-${shortId}`;

/** The link that keeps working when the page is renamed or moved. */
export const permanentPath = (shortId) => `/p/${shortId}`;

/** A screen that is not a page (the outline, the trash, a new page): `query` tells them apart, so no slug can collide. */
export function pagesHref(base, query = {}) {
  const q = new URLSearchParams(Object.entries(query).filter(([, v]) => v !== undefined && v !== null)).toString();
  return basePath(base) + (q ? `?${q}` : '');
}

function decodeAll(path) {
  try {
    return path.split('/').map(decodeURIComponent);
  } catch {
    return null;
  }
}

/** Do two paths lead to the same address, encoded or not? */
export function samePath(a, b) {
  const [x, y] = [decodeAll(a), decodeAll(b)];
  return !!x && !!y && x.length === y.length && x.every((s, i) => s === y[i]);
}

/** Read a path. Null if it is not the path of a page.
 * @returns {{ permanent: string } | { base: Base, slugs: string[] } | null} */
export function parsePath(path) {
  if (!path.startsWith('/')) return null;
  const [first, ...rest] = decodeAll(path.slice(1).replace(/\/+$/, '')) ?? [];
  if (first === 'p') return rest.length === 1 && isShortId(rest[0]) ? { permanent: rest[0] } : null;
  let base;
  let slugs;
  if (first === 'projects' && rest[1] === 'pages') [base, slugs] = [{ project: rest[0] }, rest.slice(2)];
  else if (first === 'u' && rest.length) [base, slugs] = [{ space: rest[0] }, rest.slice(1)];
  else return null;
  return slugs.length >= 1 && slugs.length <= MAX_DEPTH ? { base, slugs } : null;
}

/** Split `<slug>-<short id>`, the end of a path. */
export function splitId(segment) {
  const at = segment.lastIndexOf('-');
  const shortId = segment.slice(at + 1);
  return at > 0 && isShortId(shortId) ? { slug: segment.slice(0, at), shortId } : null;
}

/** The short id a path ends with, or null. */
export function shortIdIn(path) {
  const read = parsePath(path);
  if (!read) return null;
  return 'permanent' in read ? read.permanent : (splitId(read.slugs.at(-1))?.shortId ?? null);
}

/** The name of a page called `title` in its address. (The server also takes email addresses out.) */
export function slugify(title) {
  const words = title.toLowerCase().split(NOT_IN_SLUG).filter(Boolean).join('-');
  // A separator only with the character after it: none at the end.
  return [...words].slice(0, MAX_SLUG).join('').replace(/-$/, '') || 'untitled';
}

/** `slug`, or the first of `slug-2`, `slug-3`, ... that is not taken. @param {Set<string>} taken */
export function freeSlug(slug, taken) {
  let free = slug;
  for (let n = 2; taken.has(free); n++) {
    const suffix = `-${n}`;
    free = [...slug].slice(0, MAX_SLUG - suffix.length).join('').replace(/-+$/, '') + suffix;
  }
  return free;
}
