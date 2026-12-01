// Soft WIP limits: a move past a column's limit succeeds, and the server
// returns a structured `wip_warning`. People hear about it once per column
// per browser session (with Undo); after that the column header shows it.

import { cellOf } from './model.js';

const KEY = 'oxidocket.board.wipWarned';

/** "In Progress is over its limit (17/6)". */
export const wipNoticeText = (w) => `${w.column} is over its limit (${w.count}/${w.max_wip})`;

/**
 * Remembers which columns already got their notice in this session.
 * `storage` is sessionStorage (or a stand-in); it may be missing or throw
 * (private mode, blocked storage): then the memory of this page still holds.
 */
export function createWipNotices(storage = globalThis.sessionStorage) {
  let seen = new Set();
  try {
    seen = new Set(JSON.parse(storage?.getItem(KEY) ?? '[]'));
  } catch {
    // keep the in-memory set
  }
  return {
    /** The notice text for a warning, or null if this column already had one. */
    take(warning) {
      if (!warning?.column_id || seen.has(warning.column_id)) return null;
      seen.add(warning.column_id);
      try {
        storage?.setItem(KEY, JSON.stringify([...seen]));
      } catch {
        // in-memory only
      }
      return wipNoticeText(warning);
    },
  };
}

/** Where each card is now, as drop targets that put it back (for Undo). */
export function undoTargets(model, ids) {
  return ids
    .map((id) => ({ id, at: cellOf(model, id) }))
    .filter((x) => x.at)
    .map(({ id, at }) => ({ ids: [id], target: { col: at.col, lane: at.lane, index: at.index } }));
}
