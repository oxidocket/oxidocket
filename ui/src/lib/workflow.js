// SPDX-License-Identifier: MPL-2.0

// Workflow transitions (`GET /projects/{key}/workflow`,
// `PUT /projects/{key}/workflow/transitions`): which status an issue may move
// to from which. Unrestricted, any status may move to any other. Pure
// functions, tested in workflow.test.js.

const pair = (from, to) => ({ from_status_id: from, to_status_id: to });
const same = (t, from, to) => t.from_status_id === from && t.to_status_id === to;

/** Every move between two different statuses, in status order. */
export function allPairs(statuses) {
  return statuses.flatMap((a) => statuses.filter((b) => b.id !== a.id).map((b) => pair(a.id, b.id)));
}

export const isAllowed = (transitions, from, to) => transitions.some((t) => same(t, from, to));

/** The transitions with one move switched on or off (a new list). */
export function toggleTransition(transitions, from, to) {
  return isAllowed(transitions, from, to) ? transitions.filter((t) => !same(t, from, to)) : [...transitions, pair(from, to)];
}

/** The body for the PUT: no list when any move is allowed. */
export function workflowBody({ restricted, transitions }) {
  return { restricted, transitions: restricted ? transitions.map((t) => pair(t.from_status_id, t.to_status_id)) : [] };
}

const keyOf = (w) => (w.restricted ? w.transitions.map((t) => `${t.from_status_id}>${t.to_status_id}`).sort().join(',') : '');

/** Whether two drafts would save the same workflow. */
export const sameWorkflow = (a, b) => a.restricted === b.restricted && keyOf(a) === keyOf(b);

/**
 * Statuses a restricted workflow strands: none moves into them (the first
 * status is exempt: new issues start there), or issues in them cannot move
 * on (done statuses are exempt: finishing can be final).
 */
export function workflowIssues(statuses, { restricted, transitions }) {
  if (!restricted) return [];
  const notes = [];
  statuses.forEach((s, i) => {
    if (i > 0 && !transitions.some((t) => t.to_status_id === s.id)) notes.push(`Nothing moves into ${s.name}.`);
    if (s.category !== 'done' && !transitions.some((t) => t.from_status_id === s.id)) notes.push(`Issues in ${s.name} can’t move anywhere.`);
  });
  return notes;
}

const STEPS = { ArrowRight: [0, 1], ArrowLeft: [0, -1], ArrowDown: [1, 0], ArrowUp: [-1, 0] };

/**
 * Keyboard movement in an n × n from → to matrix (the diagonal has no
 * cell): the next cell for an arrow (skipping the diagonal; staying put at
 * an edge), Home/End for the ends of the row; null for other keys.
 * @param {number} n @param {[number, number]} at @param {string} key
 * @returns {[number, number] | null}
 */
export function gridMove(n, [r, c], key) {
  const cells = (row) => [...Array(n).keys()].filter((col) => col !== row);
  if (key === 'Home') return [r, cells(r)[0]];
  if (key === 'End') return [r, cells(r).at(-1)];
  const step = STEPS[key];
  if (!step) return null;
  let [nr, nc] = [r + step[0], c + step[1]];
  if (nr === nc) [nr, nc] = [nr + step[0], nc + step[1]];
  return nr >= 0 && nr < n && nc >= 0 && nc < n ? [nr, nc] : [r, c];
}
