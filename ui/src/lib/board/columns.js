// SPDX-License-Identifier: MPL-2.0

// The board column editor's state: an editable copy of the layout (pure
// functions, tested), validated like the server and sent in one
// `PUT /boards/{id}/columns` with `If-Match: "<version>"`.

/** @typedef {{ key: string, id: string|null, name: string, status_ids: string[], min_wip: number|null, max_wip: number|null, enforce: 'soft'|'hard' }} EditColumn */

let seq = 0;
const fields = (c) => ({ name: c.name, status_ids: [...c.status_ids], min_wip: c.min_wip ?? null, max_wip: c.max_wip ?? null, enforce: c.enforce ?? 'soft' });

/** @returns {EditColumn[]} */
export const layoutOf = (board) => board.columns.map((c) => ({ key: c.id, id: c.id, ...fields(c) }));

export const isDirty = (layout, board) => JSON.stringify(toPayload(layout)) !== JSON.stringify(toPayload(layoutOf(board)));

export const addColumn = (layout, name = 'New column') => [...layout, { key: `new-${++seq}`, id: null, name, status_ids: [], min_wip: null, max_wip: null, enforce: 'soft' }];

export const updateColumn = (layout, i, patch) => layout.map((c, j) => (j === i ? { ...c, ...patch } : c));

export const removeColumn = (layout, i) => layout.filter((_, j) => j !== i);

/** Move column `i` by `delta` places (unchanged at the ends). */
export function moveColumn(layout, i, delta) {
  const j = i + delta;
  if (j < 0 || j >= layout.length) return layout;
  const out = [...layout];
  const [c] = out.splice(i, 1);
  out.splice(j, 0, c);
  return out;
}

/** Show a status in the column with this key (null: in none). A status is in one column at most. */
export const mapStatus = (layout, statusId, key) =>
  layout.map((c) => {
    const without = c.status_ids.filter((s) => s !== statusId);
    return { ...c, status_ids: c.key === key ? [...without, statusId] : without };
  });

/** Statuses no column shows (their issues are not on the board). */
export function unmapped(layout, statuses) {
  const shown = new Set(layout.flatMap((c) => c.status_ids));
  return statuses.filter((s) => !shown.has(s.id));
}

/** Problems to fix before saving: `{ columns: [..] }` and per column index `{ field: message }`. */
export function validate(layout) {
  if (!layout.length) return { columns: ['Keep at least one column'] };
  const errors = {};
  layout.forEach((c, i) => {
    const e = {};
    if (!c.name.trim()) e.name = 'Name the column';
    else if (c.name.trim().length > 60) e.name = 'At most 60 characters';
    if (c.max_wip != null && c.max_wip < 1) e.max_wip = 'At least 1';
    if (c.min_wip != null && c.min_wip < 0) e.min_wip = 'Not below 0';
    if (c.min_wip != null && c.max_wip != null && c.max_wip >= 1 && c.min_wip > c.max_wip) e.min_wip = 'The minimum is above the maximum';
    if (Object.keys(e).length) errors[i] = e;
  });
  return errors;
}

export function toPayload(layout) {
  return { columns: layout.map((c) => ({ ...(c.id ? { id: c.id } : {}), ...fields({ ...c, name: c.name.trim() }) })) };
}

/** Server field errors (`columns[1].name`) by column index. */
export function columnErrors(fieldErrors = {}) {
  const out = {};
  for (const [k, v] of Object.entries(fieldErrors)) {
    const m = /^columns\[(\d+)\]\.(\w+)$/.exec(k);
    if (m) out[m[1]] = { ...(out[m[1]] ?? {}), [m[2]]: v[0] };
    else out[k] = v;
  }
  return out;
}
