// SPDX-License-Identifier: MPL-2.0

// The issues and pages you opened last (GET/POST /search/recent), for Home and
// the palette on any device. Recording is best effort and silent; skipped while
// writes are paused for maintenance (a view is not worth a notice).
import { api } from '../lib/api.js';
import { writesPaused } from '../state/instance.svelte.js';

/** @param {{ issue: string } | { page: string }} what an issue by key, or a page by id */
export async function recordView(what) {
  if (writesPaused()) return;
  try {
    await api.post('/search/recent', what);
  } catch {
    /* the next view counts */
  }
}

/** Newest first. What you may no longer see is left out by the server. @returns {Promise<Array<{ issue?: any, page?: any }>>} */
export async function loadViewed(limit, opts) {
  const { items = [], pages = [], order = [] } = await api.get(`/search/recent?limit=${limit}`, opts);
  const byId = new Map([...items.map((issue) => [issue.id, { issue }]), ...pages.map((page) => [page.id, { page }])]);
  return order.map((id) => byId.get(id)).filter(Boolean).slice(0, limit);
}
