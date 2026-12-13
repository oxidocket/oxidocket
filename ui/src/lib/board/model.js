// SPDX-License-Identifier: MPL-2.0

// The board as plain, immutable data: columns × lanes → cells of cards.
// Pure functions only (tested in model.test.js); the store (store.js) owns
// requests and timing.
//
// A cell holds the cards loaded so far, in board order, plus the true count
// from the server. Columns can be partly loaded (`next` cursor), so a card
// that ranks after the last loaded card is counted but not shown: it appears
// when the user loads more.

/** @typedef {{ id: string, key: string, summary: string, type_id: string, status_id: string, priority: string,
 *   assignee_id: string|null, estimate: number|null, parent_id: string|null, labels: string[], rank: string|null,
 *   sprint_id: string|null }} Card */
/** @typedef {{ col: string, lane: string, cards: Card[], count: number, points: number, next: string|null }} Cell */
/** @typedef {{ col: string, lane: string, index?: number }} Target */

export const cellKey = (col, lane) => `${col}|${lane}`;

const pts = (card) => Number(card?.estimate) || 0;

/** Order of ranks: plain string order, unranked (`null`) last. */
export function compareRank(a, b) {
  if (a === b) return 0;
  if (a == null) return 1;
  if (b == null) return -1;
  return a < b ? -1 : 1;
}

/** The lane a card belongs in, for a swimlane mode (ids as the server gives them). */
export function laneFor(mode, card) {
  switch (mode) {
    case 'assignee':
      return card.assignee_id ?? 'none';
    case 'parent':
      return card.parent_id ?? 'none';
    case 'priority':
      return card.priority;
    case 'type':
      return card.type_id;
    default:
      return 'all';
  }
}

/** Same rules as the server (`agile::wip`). */
export function wipState({ count, min_wip = null, max_wip = null }) {
  if (max_wip != null && count > max_wip) return 'over';
  if (max_wip != null && count === max_wip) return 'at_limit';
  if (min_wip != null && count < min_wip) return 'under';
  return 'ok';
}

/** @param {any} view GET /boards/{id}/view */
export function fromView(view) {
  const cells = new Map();
  for (const c of view.columns) {
    for (const l of c.lanes) {
      cells.set(cellKey(c.id, l.lane), { col: c.id, lane: l.lane, cards: l.cards, count: l.count, points: l.points, next: l.next_cursor ?? null });
    }
  }
  return {
    board: view.board,
    sprints: view.sprints ?? [],
    filterApplied: view.filter_applied !== false,
    total: view.total,
    columnLimit: view.column_limit,
    lanes: view.lanes.map((l) => ({ ...l })),
    columns: view.columns.map(({ lanes: _, next_cursor: __, ...c }) => c),
    cells,
    lookups: view.lookups,
  };
}

/** Where a card is shown, or null. */
export function cellOf(model, cardId) {
  for (const cell of model.cells.values()) {
    const index = cell.cards.findIndex((c) => c.id === cardId);
    if (index >= 0) return { col: cell.col, lane: cell.lane, index };
  }
  return null;
}

export function findCard(model, cardId) {
  const at = cellOf(model, cardId);
  return at ? model.cells.get(cellKey(at.col, at.lane)).cards[at.index] : null;
}

/** The column showing a status, or null if the board doesn't show it. */
export function columnForStatus(model, statusId) {
  return model.columns.find((c) => c.status_ids.includes(statusId))?.id ?? null;
}

// Add `delta` cards (and points) to a cell, its column and its lane.
function adjust(model, col, lane, delta, points) {
  const key = cellKey(col, lane);
  const cell = model.cells.get(key);
  if (cell) model.cells.set(key, { ...cell, count: Math.max(0, cell.count + delta), points: Math.max(0, cell.points + points) });
  model.columns = model.columns.map((c) => {
    if (c.id !== col) return c;
    const next = { ...c, count: Math.max(0, c.count + delta), points: Math.max(0, c.points + points) };
    return { ...next, wip: wipState(next) };
  });
  model.lanes = model.lanes.map((l) => (l.id === lane ? { ...l, count: Math.max(0, l.count + delta), points: Math.max(0, l.points + points) } : l));
}

const copy = (model) => ({ ...model, cells: new Map(model.cells) });

/** Take a card off the board (deleted, or left its scope). */
export function removeCard(model, cardId) {
  const at = cellOf(model, cardId);
  if (!at) return model;
  const m = copy(model);
  const key = cellKey(at.col, at.lane);
  const cell = m.cells.get(key);
  const card = cell.cards[at.index];
  m.cells.set(key, { ...cell, cards: cell.cards.filter((c) => c.id !== cardId) });
  adjust(m, at.col, at.lane, -1, -pts(card));
  m.total = Math.max(0, m.total - 1);
  return m;
}

/**
 * Put a card in a cell: at `index` (a drop), or where its rank sorts. A card
 * that sorts after the loaded window of a partly loaded cell is counted only.
 * Counts, points and WIP follow, unless `count: false` (a card the board
 * didn't hold may already be in the totals: the server's counts decide).
 * @param {Target} target
 */
export function placeCard(model, card, target, { count = true } = {}) {
  const known = !!cellOf(model, card.id);
  const m = known ? copy(removeCard(model, card.id)) : copy(model);
  if (known) m.total += 1;
  const key = cellKey(target.col, target.lane);
  const cell = m.cells.get(key) ?? { col: target.col, lane: target.lane, cards: [], count: 0, points: 0, next: null };
  let index = target.index;
  if (index == null) {
    index = cell.cards.findIndex((c) => compareRank(c.rank, card.rank) > 0);
    if (index < 0) index = cell.next ? -1 : cell.cards.length;
  }
  const cards = index < 0 ? cell.cards : [...cell.cards.slice(0, index), card, ...cell.cards.slice(index)];
  m.cells.set(key, { ...cell, cards });
  if (known || count) {
    adjust(m, target.col, target.lane, 1, pts(card));
    if (!known) m.total += 1;
  }
  return m;
}

/** Keys of the cards a drop lands between (`before` it, `after` it), ignoring the moving cards. */
export function neighbours(model, target, movingIds) {
  const cell = model.cells.get(cellKey(target.col, target.lane));
  const rest = (cell?.cards ?? []).filter((c) => !movingIds.includes(c.id));
  const index = Math.min(target.index ?? rest.length, rest.length);
  return { before: rest[index]?.key ?? null, after: rest[index - 1]?.key ?? null };
}

/**
 * Columns every moving card may go to under the workflow: those showing
 * the card's status or a status it may move to. `targets(statusId)` lists
 * the allowed statuses (itself included); null when unrestricted.
 * @returns {Set<string>|null}
 */
export function allowedColumns(model, cards, targets) {
  if (!targets) return null;
  const ok = new Set(model.columns.map((c) => c.id));
  for (const card of cards) {
    const to = new Set(targets(card.status_id));
    for (const c of model.columns) if (!c.status_ids.some((s) => s === card.status_id || to.has(s))) ok.delete(c.id);
  }
  return ok;
}

/** The model with only the cards `keep` accepts (quick filters); counts stay true totals. */
export function filterModel(model, keep) {
  if (!keep) return model;
  const cells = new Map();
  for (const [k, cell] of model.cells) cells.set(k, { ...cell, cards: cell.cards.filter(keep) });
  return { ...model, cells };
}

/**
 * A drop slot counted among the shown cards (`display`, filtered) as a
 * position among all loaded cards: before the shown card at the slot, or
 * just after the last shown card.
 */
export function toModelTarget(model, display, target, movingIds) {
  const key = cellKey(target.col, target.lane);
  const all = (model.cells.get(key)?.cards ?? []).filter((c) => !movingIds.includes(c.id));
  const shown = (display.cells.get(key)?.cards ?? []).filter((c) => !movingIds.includes(c.id));
  const before = shown[target.index];
  if (before) return { ...target, index: all.findIndex((c) => c.id === before.id) };
  const last = shown.at(-1);
  return { ...target, index: last ? all.findIndex((c) => c.id === last.id) + 1 : Math.min(target.index, all.length) };
}

/** Replace a shown card's data in place (same position). */
function patchCard(model, cardId, patch) {
  const at = cellOf(model, cardId);
  if (!at) return model;
  const m = copy(model);
  const key = cellKey(at.col, at.lane);
  const cell = m.cells.get(key);
  m.cells.set(key, { ...cell, cards: cell.cards.map((c, i) => (i === at.index ? { ...c, ...patch } : c)) });
  return m;
}

/** True counts, points and WIP from a fresh view (`?limit=1` is enough); the loaded cards stay. */
export function applyStats(model, view) {
  const m = copy(model);
  const cols = new Map(view.columns.map((c) => [c.id, c]));
  m.columns = m.columns.map((c) => {
    const v = cols.get(c.id);
    return v ? { ...c, count: v.count, points: v.points, wip: v.wip, min_wip: v.min_wip, max_wip: v.max_wip, enforce: v.enforce } : c;
  });
  const lanes = new Map(view.lanes.map((l) => [l.id, l]));
  m.lanes = m.lanes.map((l) => (lanes.has(l.id) ? { ...l, count: lanes.get(l.id).count, points: lanes.get(l.id).points } : l));
  for (const c of view.columns) {
    for (const l of c.lanes) {
      const key = cellKey(c.id, l.lane);
      const cell = m.cells.get(key);
      if (cell) m.cells.set(key, { ...cell, count: l.count, points: l.points });
    }
  }
  m.total = view.total;
  return m;
}

/** The server's answer to a move: the card as saved, and true column and lane stats. */
export function applyMoved(model, moved) {
  let m = moved.card ? patchCard(model, moved.card.id, moved.card) : model;
  m = copy(m);
  const stats = new Map(moved.columns.map((c) => [c.id, c]));
  m.columns = m.columns.map((c) => (stats.has(c.id) ? { ...c, ...stats.get(c.id) } : c));
  for (const l of moved.lanes ?? []) {
    const key = cellKey(l.column_id, l.lane);
    const cell = m.cells.get(key);
    if (cell) m.cells.set(key, { ...cell, count: l.count, points: l.points });
  }
  return m;
}

/** Add a page of a cell's cards (load more). */
export function appendPage(model, col, lane, page) {
  const m = copy(model);
  const key = cellKey(col, lane);
  const cell = m.cells.get(key);
  if (!cell) return model;
  const seen = new Set(cell.cards.map((c) => c.id));
  m.cells.set(key, { ...cell, cards: [...cell.cards, ...page.items.filter((c) => !seen.has(c.id))], next: page.next_cursor ?? null });
  m.lookups = mergeLookups(m.lookups, page.lookups);
  return m;
}

export function mergeLookups(a, b) {
  if (!b) return a;
  const out = { ...a };
  for (const [k, v] of Object.entries(b)) out[k] = { ...(a?.[k] ?? {}), ...v };
  return out;
}

/** A card from an issue as the issues API returns it. */
export function cardFromIssue(issue) {
  return {
    id: issue.id,
    key: issue.key,
    summary: issue.summary,
    type_id: issue.type?.id ?? issue.type_id,
    status_id: issue.status?.id ?? issue.status_id,
    priority: issue.priority,
    assignee_id: issue.assignee?.id ?? null,
    estimate: issue.estimate ?? null,
    parent_id: issue.parent?.id ?? null,
    labels: issue.labels ?? [],
    rank: issue.rank ?? null,
    sprint_id: issue.sprint?.id ?? issue.sprint_id ?? null,
  };
}

/**
 * Place a card where the board shows it now (from its status and fields),
 * or take it off if no column shows its status. Returns `reload` when it
 * belongs in a lane the board doesn't have yet.
 */
export function settleCard(model, card, { col = columnForStatus(model, card.status_id), lane = laneFor(model.board.swimlanes, card), count = true } = {}) {
  if (!col) return { model: removeCard(model, card.id), reload: false };
  if (!model.lanes.some((l) => l.id === lane)) return { model: removeCard(model, card.id), reload: true };
  return { model: placeCard(model, card, { col, lane }, { count }), reload: false };
}

const has = (list) => Array.isArray(list) && list.length > 0;

/**
 * Does the board's scope include this card? Mirrors the server's scope
 * clause (`agile::filter`). `null` when it can't tell locally (an evaluated
 * OQL scope): reload instead.
 */
export function inScope(model, card) {
  const { board } = model;
  if (board.kind === 'scrum' && !model.sprints.some((s) => s.id === card.sprint_id)) return false;
  if (board.filter_oql && model.filterApplied) return null;
  const f = board.filter;
  if (!f) return true;
  if (has(f.type_ids) && !f.type_ids.includes(card.type_id)) return false;
  if (has(f.labels) && !card.labels.some((l) => f.labels.includes(l))) return false;
  if ((has(f.assignee_ids) || f.unassigned) && !((f.assignee_ids ?? []).includes(card.assignee_id) || (f.unassigned && card.assignee_id == null))) return false;
  if (has(f.priorities) && !f.priorities.includes(card.priority)) return false;
  if (has(f.parent_ids) && !f.parent_ids.includes(card.parent_id)) return false;
  return true;
}

// Fields that change what a card shows (others, like the description, don't).
const CARD_FIELDS = new Set(['summary', 'status', 'assignee', 'priority', 'type', 'parent', 'labels', 'estimate', 'rank', 'sprint']);

function rerank(model, ranks) {
  let m = model;
  for (const { id, rank } of ranks) {
    const card = findCard(m, id);
    if (!card) continue;
    const at = cellOf(m, id);
    m = placeCard(m, { ...card, rank }, { col: at.col, lane: at.lane });
  }
  return m;
}

/**
 * Apply a live event. Returns the new model, keys of cards to fetch (the
 * event doesn't carry everything a card shows), and whether to reload the
 * view (the board's layout or sprints changed, or a change was too large to
 * describe), and whether to `reconcile` counts with the server (the event
 * was about a card this model doesn't hold, which may still be counted).
 * @returns {{ model: any, fetch: string[], reload: boolean, reconcile: boolean }}
 */
export function applyEvent(model, ev) {
  const d = ev.data ?? {};
  const none = { model, fetch: [], reload: false, reconcile: false };
  const ownBoard = d.board_id === model.board.id;
  switch (ev.kind) {
    case 'board.card_moved': {
      const card = findCard(model, d.id);
      const sharedRank = ownBoard || (d.rank_scope === 'project' && model.board.ordering === 'project');
      const fields = { status_id: d.status_id, assignee_id: d.assignee_id ?? null, priority: d.priority, parent_id: d.parent_id ?? null, type_id: d.type_id };
      const col = ownBoard && model.columns.some((c) => c.id === d.to_column) ? d.to_column : columnForStatus(model, d.status_id);
      // Not loaded here, but maybe counted: show it if it lands in view, and let the server recount.
      if (!card) return { ...none, fetch: col ? [d.key] : [], reconcile: true };
      const next = { ...card, ...fields, rank: sharedRank ? (d.rank ?? card.rank) : card.rank };
      const lane = ownBoard && d.lane ? d.lane : laneFor(model.board.swimlanes, next);
      const r = settleCard(model, next, { col, lane });
      return { ...r, fetch: [], reconcile: false };
    }
    case 'board.reranked':
      if (!ev.data || !Array.isArray(d.ranks)) return { ...none, reload: true };
      return ownBoard && model.board.ordering === 'board' ? { ...none, model: rerank(model, d.ranks) } : none;
    case 'issues.reranked':
      if (model.board.ordering !== 'project') return none;
      if (!Array.isArray(d.ranks)) return { ...none, reload: true };
      return { ...none, model: rerank(model, d.ranks) };
    case 'issue.updated':
    case 'issue.created': {
      const shown = findCard(model, d.id);
      const relevant = ev.kind === 'issue.created' || !shown || (d.fields ?? []).some((f) => CARD_FIELDS.has(f));
      return { ...none, fetch: relevant && d.key ? [d.key] : [], reconcile: !shown };
    }
    case 'issue.deleted':
      return findCard(model, d.id) ? { ...none, model: removeCard(model, d.id) } : { ...none, reconcile: true };
    case 'board.updated':
    case 'board.deleted':
      return { ...none, reload: d.id === model.board.id };
    default:
      if (ev.kind.startsWith('sprint.')) return { ...none, reload: ownBoard };
      return none;
  }
}
