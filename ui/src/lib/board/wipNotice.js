// SPDX-License-Identifier: MPL-2.0

// Moves and soft WIP limits. Every move offers Undo (a quiet toast, or `z`).
// A move past a column's limit succeeds, and the server returns a structured
// `wip_warning`: the toast says so once per column per browser session;
// after that the column header shows it.

import { cellKey, cellOf } from './model.js';

const KEY = 'oxidocket.board.wipWarned';

/** "In Progress is over its limit (17/6)". */
export const wipNoticeText = (w) => `${w.column} is over its limit (${w.count}/${w.max_wip})`;

/** A move's toast: what moved, after the limit notice when there is one. */
export function moveToastText(keys, notice = null) {
  const what = keys.length > 1 ? `${keys.length} cards` : keys[0];
  return notice ? `${notice}. Moved ${what}` : `Moved ${what}`;
}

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

/**
 * What Undo may replay: cards still in the cell the move put them in
 * (`after`, from undoTargets right after the move). A card someone else has
 * moved since is skipped (its key is listed), so Undo never overwrites
 * their move.
 */
export function planUndo(model, back, after) {
  const placed = new Map(after.map((a) => [a.ids[0], a.target]));
  const replay = [];
  const skipped = [];
  for (const b of back) {
    const id = b.ids[0];
    const now = cellOf(model, id);
    const was = placed.get(id);
    if (now && was && now.col === was.col && now.lane === was.lane) replay.push(b);
    else skipped.push(b.key);
  }
  return { replay, skipped };
}

/** "UXB-11 was moved by someone else, so it wasn't undone." */
export function undoSkippedText(keys) {
  const one = keys.length === 1;
  return `${keys.join(', ')} ${one ? 'was' : 'were'} moved by someone else, so ${one ? "it wasn't" : "they weren't"} undone.`;
}

/** Where each card is now, as drop targets that put it back (for Undo). */
export function undoTargets(model, ids) {
  return ids
    .map((id) => ({ id, at: cellOf(model, id) }))
    .filter((x) => x.at)
    .map(({ id, at }) => ({
      ids: [id],
      key: model.cells.get(cellKey(at.col, at.lane)).cards[at.index].key,
      target: { col: at.col, lane: at.lane, index: at.index },
    }));
}
