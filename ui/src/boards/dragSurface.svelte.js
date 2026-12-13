// SPDX-License-Identifier: MPL-2.0

// What the board and the backlog share: card selection, a roving focus
// cursor, keyboard moves and pointer drags over lists of cards laid out as
// a board model (columns × lanes → cells; the backlog is one column with a
// lane per list). The screen supplies the model, the drop and the words.
//
// Keyboard: arrows move the cursor, X selects, Space picks up (with the
// rest of the selection), arrows move the drop slot, Space drops, Escape
// (or Tab) cancels. Every step is announced.

import { tick } from 'svelte';
import { cellKey } from '../lib/board/model.js';
import { describeDrop, pickUp, step } from '../lib/board/keyboardDrag.js';
import { slotAt, slotFromCenters } from '../lib/board/virtual.js';
import { createPointerDrag, scrollablesAt } from './pointerDrag.js';

const KEY_DIR = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Home: 'home', End: 'end' };

/**
 * @typedef {{
 *   display: () => any,                       the shown (filtered) model
 *   findCard: (id: string) => any,
 *   canMove: () => boolean,
 *   lockedMessage: () => string,               said when a move isn't allowed
 *   rowHeight: () => number,
 *   hold: () => void, release: () => void,     pause/resume live updates
 *   drop: (ids: string[], target: any, mode: 'pointer'|'keyboard') => Promise<void>,
 *   open: (card: any) => void,
 *   describe?: (model: any, s: any) => string, the drop position in words
 *   noun?: [string, string],                   'card', 'cards'
 *   allowed?: (cards: any[]) => Set<string>|null,  columns the cards may go to (workflow)
 * }} SurfaceOptions
 */

export class DragSurface {
  selection = $state.raw(new Set());
  focusId = $state(null);
  announce = $state('');
  /** @type {null | { mode: 'pointer'|'keyboard', ids: string[], cards: any[], origin: any, target: any, x?: number, y?: number, dx?: number, dy?: number, width?: number }} */
  drag = $state(null);
  /** The element holding the lists (focus target during keyboard moves; auto-scroll root). */
  root = $state(/** @type {HTMLElement|null} */ (null));

  /** @param {SurfaceOptions} o */
  constructor(o) {
    this.o = o;
    this.describe = o.describe ?? describeDrop;
    this.noun = o.noun ?? ['card', 'cards'];
    this.pointer = createPointerDrag({
      item: (t) => t.closest?.('[data-list] [data-card]') ?? null,
      enabled: () => this.o.canMove() && !this.drag,
      begin: (el, geo) => {
        const card = this.o.findCard(el.dataset.card);
        if (card) this.begin('pointer', card, geo);
        return !!card;
      },
      over: (x, y) => {
        if (this.drag?.mode !== 'pointer') return;
        this.drag = { ...this.drag, x, y };
        this.hit(x, y);
      },
      drop: () => this.drop(),
      cancel: () => this.cancel(),
      scrollables: (x, y) => scrollablesAt(x, y, this.root),
    });
  }

  say = (text) => {
    this.announce = '';
    tick().then(() => (this.announce = text));
  };

  /** Shown cards of a cell, without the moving ones. */
  shownCards = (col, lane, without = []) => (this.o.display()?.cells.get(cellKey(col, lane))?.cards ?? []).filter((c) => !without.includes(c.id));

  toggleSelect = (card) => {
    const next = new Set(this.selection);
    if (next.has(card.id)) next.delete(card.id);
    else next.add(card.id);
    this.selection = next;
    this.say(`${card.key} ${next.has(card.id) ? 'selected' : 'deselected'}, ${next.size} selected`);
  };

  clearSelection = () => {
    this.selection = new Set();
  };

  /** The cards a drag of `card` moves: the selection (in display order) if it includes it. */
  movingIds(card) {
    if (!this.selection.has(card.id)) return [card.id];
    const m = this.o.display();
    const ordered = [];
    for (const c of m.columns) for (const l of m.lanes) for (const x of m.cells.get(cellKey(c.id, l.id))?.cards ?? []) if (this.selection.has(x.id)) ordered.push(x.id);
    return ordered;
  }

  begin(mode, card, extra = {}) {
    const display = this.o.display();
    const ids = this.movingIds(card);
    const s = pickUp(display, ids);
    if (!s) return;
    this.o.hold();
    const cards = ids.map((id) => this.o.findCard(id)).filter(Boolean);
    this.drag = { mode, ids, cards, origin: s.origin, target: s.target, allowed: this.o.allowed?.(cards) ?? null, ...extra };
    // The picked-up cards leave their list: the container keeps focus meanwhile.
    if (mode === 'keyboard') tick().then(() => this.root?.focus({ preventScroll: true }));
    const n = ids.length;
    this.say(`Picked up ${n > 1 ? `${n} ${this.noun[1]}` : card.key}. ${this.describe(display, s)}. Use the arrow keys to move, Space to drop, Escape to cancel.`);
  }

  cancel = () => {
    if (!this.drag) return;
    const { mode, ids } = this.drag;
    this.drag = null;
    this.o.release();
    this.say('Move cancelled.');
    if (mode === 'keyboard') this.focusCard(ids[0]);
  };

  drop = async () => {
    const d = this.drag;
    if (!d) return;
    this.drag = null;
    this.o.release();
    if (!d.target) return this.say('Move cancelled.');
    await this.o.drop(d.ids, d.target, d.mode);
    if (d.mode === 'keyboard') this.focusCard(d.ids[0]);
  };

  /** The drop slot under the pointer. */
  hit(x, y) {
    if (!this.drag) return;
    const under = document.elementFromPoint(x, y);
    const list = under?.closest('[data-list]') ?? under?.closest('[data-drop]')?.querySelector('[data-list]');
    if (!list) return void (this.drag = { ...this.drag, target: null });
    const { col, lane } = /** @type {HTMLElement} */ (list).dataset;
    // The workflow doesn't allow these cards there: no drop slot.
    if (this.drag.allowed && !this.drag.allowed.has(col)) return void (this.drag = { ...this.drag, target: null });
    let index;
    if (list.classList.contains('virtual')) {
      const rect = list.getBoundingClientRect();
      index = slotAt({ y, top: rect.top, scrollTop: list.scrollTop, rowHeight: this.o.rowHeight(), count: this.shownCards(col, lane, this.drag.ids).length });
    } else {
      // Naturally sized cards: measure them (the open slot's own card is not one of them).
      const centers = [...list.querySelectorAll('.item > [data-card]')].map((el) => {
        const r = el.getBoundingClientRect();
        return r.top + r.height / 2;
      });
      index = slotFromCenters(centers, y);
    }
    const t = this.drag.target;
    if (!t || t.col !== col || t.lane !== lane || t.index !== index) this.drag = { ...this.drag, target: { col, lane, index } };
  }

  /** The drop slot of a cell, if the drag is over it. */
  slotFor = (col, lane) => {
    const d = this.drag;
    return d?.target && d.target.col === col && d.target.lane === lane ? { index: d.target.index, cards: d.mode === 'keyboard' ? d.cards : [], height: d.height } : null;
  };

  focusCard = (id) => {
    if (!id) return;
    this.focusId = id;
    tick().then(() => {
      const el = /** @type {HTMLElement|null} */ (this.root?.querySelector(`[data-list] [data-card="${CSS.escape(id)}"]`) ?? null);
      el?.focus({ preventScroll: true });
      el?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    });
  };

  /** Keep the cursor on a shown card; start on the first. Call from an effect. */
  syncFocus() {
    const m = this.o.display();
    if (!m) return;
    const all = [...m.cells.values()].flatMap((c) => c.cards);
    if (all.length && (!this.focusId || !all.some((c) => c.id === this.focusId))) this.focusId = all[0].id;
  }

  /** The shown card next to `card` in a direction (across lanes and columns at the edges). */
  neighbour(card, dir) {
    const m = this.o.display();
    const cols = m.columns.map((c) => c.id);
    const lanes = m.lanes.map((l) => l.id);
    let at = null;
    for (const c of cols)
      for (const l of lanes) {
        const i = this.shownCards(c, l).findIndex((x) => x.id === card.id);
        if (i >= 0) at = { c, l, i };
      }
    if (!at) return null;
    if (dir === 'up' || dir === 'down') {
      const here = this.shownCards(at.c, at.l);
      const j = at.i + (dir === 'up' ? -1 : 1);
      if (here[j]) return here[j];
      let li = lanes.indexOf(at.l);
      while ((li += dir === 'up' ? -1 : 1) >= 0 && li < lanes.length) {
        const other = this.shownCards(at.c, lanes[li]);
        if (other.length) return dir === 'up' ? other.at(-1) : other[0];
      }
      return null;
    }
    let ci = cols.indexOf(at.c);
    while ((ci += dir === 'left' ? -1 : 1) >= 0 && ci < cols.length) {
      const other = this.shownCards(cols[ci], at.l);
      if (other.length) return other[Math.min(at.i, other.length - 1)];
    }
    return null;
  }

  /** Keys while a keyboard move is in progress (the container has focus). */
  onRootKey = (e) => {
    if (this.drag?.mode !== 'keyboard' || e.altKey || e.metaKey || e.ctrlKey) return;
    const dir = KEY_DIR[e.key];
    if (!dir && ![' ', 'Enter', 'Escape', 'Tab'].includes(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    if (dir) {
      const display = this.o.display();
      this.drag = { ...this.drag, ...step(display, this.drag, dir, { allowed: this.drag.allowed }) };
      this.say(this.describe(display, this.drag));
      tick().then(() => this.root?.querySelector('.slot')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }));
    } else if (e.key === 'Escape' || e.key === 'Tab') this.cancel();
    else this.drop();
  };

  onCardKey = (card, e) => {
    if (e.altKey || e.metaKey || e.ctrlKey || this.drag) return;
    const dir = KEY_DIR[e.key];
    if (dir && dir !== 'home' && dir !== 'end') {
      e.preventDefault();
      const next = this.neighbour(card, dir);
      if (next) this.focusCard(next.id);
    } else if (e.key === ' ') {
      e.preventDefault();
      // Not to the container: it would read this Space as the drop.
      e.stopPropagation();
      if (!this.o.canMove()) return this.say(this.o.lockedMessage());
      this.begin('keyboard', card);
    } else if (e.key === 'x' || e.key === 'X') {
      e.preventDefault();
      e.stopPropagation();
      this.toggleSelect(card);
    } else if (e.key === 'Escape' && this.selection.size) {
      e.stopPropagation();
      this.clearSelection();
      this.say('Selection cleared.');
    }
  };

  onCardClick = (card, e) => {
    if (this.pointer.swallowClick()) return e.preventDefault();
    if (e.metaKey || e.ctrlKey || e.button === 1) return; // a new tab
    e.preventDefault();
    this.focusId = card.id;
    if (e.shiftKey) return this.toggleSelect(card);
    this.o.open(card);
  };

  onCardFocus = (card) => {
    this.focusId = card.id;
  };

  destroy() {
    this.pointer.destroy();
  }
}
