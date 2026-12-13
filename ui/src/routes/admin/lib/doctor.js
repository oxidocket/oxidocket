// SPDX-License-Identifier: MPL-2.0

// Presenting the doctor's checks. The server sends per-status titles, an
// optional in-app `action` and a `snippet` to copy; the UI only guards the
// links it renders.

const isAppPath = (h) => typeof h === 'string' && /^\/(?![/\\])/.test(h);

/** The check's in-app fix, for checks that need attention; never a link out of the app. */
export function checkAction(check) {
  const a = check?.action;
  if (check?.status === 'ok' || !a?.label || !isAppPath(a.href)) return null;
  return { label: a.label, href: a.href };
}

/**
 * The docs link for a check, or null. `root` is `docs_url` from GET /meta
 * (null when the server has none configured): no root, no link, rather than
 * one that may not exist for this version. `path` is relative to it, a page
 * and anchor (`operations.md#metrics`) or just an anchor (`#metrics`).
 */
export function docsUrl(path, root) {
  if (typeof root !== 'string' || !/^https?:\/\/[^/\\]/.test(root)) return null;
  if (typeof path !== 'string' || !/^([\w./-]+)?(#[\w-]+)?$/.test(path) || !path || path.includes('..')) return null;
  if (path.startsWith('#')) return root.replace(/#.*$/, '') + path;
  return root.replace(/\/?$/, '/') + path;
}
