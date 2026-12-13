// SPDX-License-Identifier: MPL-2.0

// Remember the issues you open (GET/POST /search/recent), for Home's
// "Recently viewed" on any device. Best effort and silent; skipped while
// writes are paused for maintenance (a view is not worth a notice).
import { api } from '../lib/api.js';
import { writesPaused } from '../state/instance.svelte.js';

export function recordView(key) {
  if (!key || writesPaused()) return;
  api.post('/search/recent', { issue: key }).catch(() => {});
}
