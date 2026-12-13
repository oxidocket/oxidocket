// SPDX-License-Identifier: MPL-2.0

// Keyboard moves on the board: pick cards up (space), move the drop slot
// with the arrow keys, drop (space) or cancel (escape). Pure state; the
// board screen draws the slot and announces `describeDrop` after each step.
//
// `target.index` counts slots in the target cell without the moving cards,
// the same convention as `store.move`.

import { cellKey, cellOf } from './model.js';

/** @typedef {{ ids: string[], origin: { col: string, lane: string, index: number }, target: { col: string, lane: string, index: number } }} DragState */

const rest = (model, col, lane, ids) => (model.cells.get(cellKey(col, lane))?.cards ?? []).filter((c) => !ids.includes(c.id));

/** Pick up cards; the slot starts where the first of them is. @returns {DragState|null} */
export function pickUp(model, ids) {
  const at = cellOf(model, ids[0]);
  if (!at) return null;
  const before = model.cells.get(cellKey(at.col, at.lane)).cards.slice(0, at.index).filter((c) => !ids.includes(c.id)).length;
  const origin = { col: at.col, lane: at.lane, index: before };
  return { ids, origin, target: { ...origin } };
}

/**
 * @param {DragState} s
 * @param {'up'|'down'|'left'|'right'|'home'|'end'} dir
 * @param {{ allowed?: Set<string>|null }} [opts] columns the cards may go to (others are skipped)
 * @returns {DragState}
 */
export function step(model, s, dir, { allowed = null } = {}) {
  const { col, lane, index } = s.target;
  const size = (c, l) => rest(model, c, l, s.ids).length;
  const cols = model.columns.map((c) => c.id);
  const lanes = model.lanes.map((l) => l.id);
  const ci = cols.indexOf(col);
  const li = lanes.indexOf(lane);
  let target = s.target;
  switch (dir) {
    case 'up':
      if (index > 0) target = { col, lane, index: index - 1 };
      else if (li > 0) target = { col, lane: lanes[li - 1], index: size(col, lanes[li - 1]) };
      break;
    case 'down':
      if (index < size(col, lane)) target = { col, lane, index: index + 1 };
      else if (li < lanes.length - 1) target = { col, lane: lanes[li + 1], index: 0 };
      break;
    case 'left':
    case 'right': {
      const delta = dir === 'left' ? -1 : 1;
      let j = ci + delta;
      while (cols[j] && allowed && !allowed.has(cols[j])) j += delta;
      const next = cols[j];
      if (next) target = { col: next, lane, index: Math.min(index, size(next, lane)) };
      break;
    }
    case 'home':
      target = { col, lane, index: 0 };
      break;
    case 'end':
      target = { col, lane, index: size(col, lane) };
      break;
  }
  return { ...s, target };
}

/** "Doing, Ada lane, position 2 of 5" */
export function describeDrop(model, s) {
  const { col, lane, index } = s.target;
  const name = model.columns.find((c) => c.id === col)?.name ?? '';
  const laneLabel = model.lanes.length > 1 ? `${model.lanes.find((l) => l.id === lane)?.label ?? lane} lane, ` : '';
  const total = rest(model, col, lane, s.ids).length + 1;
  return `${name}, ${laneLabel}position ${index + 1} of ${total}`;
}
