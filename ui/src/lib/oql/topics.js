// SPDX-License-Identifier: MPL-2.0

// Which projects the search page follows live. The event stream takes at
// most 100 topics for the whole tab (shared with every other screen), so
// search follows at most `max`: the projects of the results first (their
// rows update in place), then other projects you can see (whose changes may
// bring new matches).

/**
 * @param {Array<{ project_id?: string }>} items loaded results
 * @param {Array<{ id: string, is_archived?: boolean }>} projects visible projects
 * @returns {string[]} topics
 */
export function searchTopics(items, projects, max = 40) {
  const ids = new Set();
  for (const i of items) if (i.project_id && ids.size < max) ids.add(i.project_id);
  for (const p of projects) if (!p.is_archived && ids.size < max) ids.add(p.id);
  return [...ids].sort().map((id) => `project:${id}`);
}
