<script>
  // The board: columns × swimlanes of cards, live, with drag and drop by
  // pointer (mouse, pen; touch after a long press) and by keyboard. All
  // board logic lives in lib/board (tested); this component draws it and
  // turns pointer and key input into store calls.
  //
  // Keyboard: arrows move between cards, Enter opens, X selects. Space
  // picks the card up (with the other selected cards), arrows move the drop
  // slot (up/down within a column and across lanes, left/right across
  // columns), Space drops, Escape cancels. Each step is announced.
  import { tick, untrack } from 'svelte';
  import Avatar from '../components/Avatar.svelte';
  import Button from '../components/Button.svelte';
  import Dialog from '../components/Dialog.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import BoardCard from './BoardCard.svelte';
  import CardList from './CardList.svelte';
  import QuickFilters from './QuickFilters.svelte';
  import PriorityIcon from '../issues/PriorityIcon.svelte';
  import TypeIcon from '../issues/TypeIcon.svelte';
  import { api } from '../lib/api.js';
  import { createBoardStore } from '../lib/board/store.js';
  import { cellKey, filterModel, findCard, toModelTarget } from '../lib/board/model.js';
  import { describeDrop, pickUp, step } from '../lib/board/keyboardDrag.js';
  import { slotAt } from '../lib/board/virtual.js';
  import { matchesQuick, parseQuick } from '../lib/board/quickFilters.js';
  import { formatCount, formatPoints } from '../lib/format.js';
  import { tooltip } from '../lib/tooltip.js';
  import { live } from '../state/live.svelte.js';
  import { nav } from '../state/nav.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { errorText } from '../state/issues.svelte.js';
  import { density, ROW_HEIGHT } from './density.svelte.js';

  /**
   * @type {{ boardId: string, sprintId?: string|null, meta: any, projectId: string, openKey: string|null,
   *          backlogHref?: string, onopen: (key: string) => void, onstate?: (snap: any) => void }}
   */
  let { boardId, sprintId = null, meta, projectId, openKey, backlogHref, onopen, onstate } = $props();

  let snap = $state.raw({ status: 'loading', model: null, error: null, loading: new Set(), flash: new Set() });
  /** @type {ReturnType<typeof createBoardStore>|null} */ let store = null;
  const me = $derived(session.user?.id ?? null);

  $effect(() => {
    const s = createBoardStore({ api, boardId, sprintId, me: untrack(() => me), onChange: (v) => (snap = v) });
    store = s;
    s.load();
    return () => {
      s.destroy();
      if (store === s) store = null;
    };
  });
  $effect(() => {
    const s = store;
    if (!s || !projectId) return;
    // Board moves arrive on the project topic (and the issue topic, for
    // issue screens); one subscription covers every card.
    return live.subscribe([`project:${projectId}`], (ev) => s.handle(ev));
  });
  $effect(() => onstate?.(snap));

  const model = $derived(snap.model);
  const quick = $derived(parseQuick(nav.query));
  const display = $derived(model ? filterModel(model, (c) => matchesQuick(quick, c, me)) : null);
  const canMove = $derived(meta.canEdit);
  const lanesOn = $derived(!!model && model.board.swimlanes !== 'none');
  const rowH = $derived(ROW_HEIGHT[density.value]);

  // ------------------------------------------------------------ selection

  let selection = $state.raw(new Set());
  let focusId = $state(null);
  let announce = $state('');
  let instructionsId = `board-help-${Math.random().toString(36).slice(2, 8)}`;

  /** Shown cards of a cell, without the moving ones. */
  function shownCards(col, lane, without = []) {
    return (display?.cells.get(cellKey(col, lane))?.cards ?? []).filter((c) => !without.includes(c.id));
  }
  const say = (text) => {
    announce = '';
    tick().then(() => (announce = text));
  };

  function toggleSelect(card) {
    const next = new Set(selection);
    if (next.has(card.id)) next.delete(card.id);
    else next.add(card.id);
    selection = next;
    say(`${card.key} ${next.has(card.id) ? 'selected' : 'deselected'}, ${next.size} selected`);
  }

  /** The cards a drag of `card` moves: the selection (in board order) if it includes it. */
  function movingIds(card) {
    if (!selection.has(card.id)) return [card.id];
    const ordered = [];
    for (const c of model.columns) for (const l of model.lanes) for (const x of display.cells.get(cellKey(c.id, l.id))?.cards ?? []) if (selection.has(x.id)) ordered.push(x.id);
    return ordered;
  }

  // ------------------------------------------------------------------- drag

  /** @type {{ mode: 'pointer'|'keyboard', ids: string[], cards: any[], origin: any, target: any, x?: number, y?: number, dx?: number, dy?: number, width?: number } | null} */
  let drag = $state(null);
  /** @type {HTMLElement} */ let scroller = $state();

  function begin(mode, card, extra = {}) {
    const ids = movingIds(card);
    const s = pickUp(display, ids);
    if (!s) return;
    store?.hold();
    drag = { mode, ids, cards: ids.map((id) => findCard(model, id)).filter(Boolean), origin: s.origin, target: s.target, ...extra };
    // The picked-up cards leave their list: the board keeps focus meanwhile.
    if (mode === 'keyboard') tick().then(() => scroller?.focus({ preventScroll: true }));
    const n = ids.length;
    say(`Picked up ${n > 1 ? `${n} cards` : card.key}. ${describeDrop(display, s)}. Use the arrow keys to move, Space to drop, Escape to cancel.`);
  }

  function cancel() {
    if (!drag) return;
    const mode = drag.mode;
    const first = drag.ids[0];
    drag = null;
    store?.release();
    say('Move cancelled.');
    if (mode === 'keyboard') focusCard(first);
  }

  /** Is a drop here refused by this board's hard WIP limit (before asking the server)? */
  function hardBlocked(d) {
    if (!d?.target) return null;
    const col = model.columns.find((c) => c.id === d.target.col);
    if (!col || col.enforce !== 'hard' || col.max_wip == null) return null;
    const arriving = d.ids.filter((id) => !col.status_ids.includes(findCard(model, id)?.status_id)).length;
    return arriving && col.count + arriving > col.max_wip ? col : null;
  }

  let wipDialog = $state(null);

  async function drop() {
    const d = drag;
    if (!d) return;
    drag = null;
    store?.release();
    if (!d.target) return say('Move cancelled.');
    const target = toModelTarget(model, display, d.target, d.ids);
    const blocked = hardBlocked(d);
    if (blocked) {
      wipDialog = {
        wip: { column: blocked.name, board: model.board.name, board_id: model.board.id, count: blocked.count, max_wip: blocked.max_wip, can_override: meta.isAdmin },
        ids: d.ids,
        target,
      };
      say(`${blocked.name} is at its limit of ${blocked.max_wip}. Not moved.`);
      return;
    }
    await run(d.ids, target, {}, d.mode === 'keyboard');
  }

  async function run(ids, target, opts, refocus) {
    if (!store) return;
    const names = ids.map((id) => findCard(model, id)?.key).filter(Boolean);
    const r = await store.move(ids, target, opts);
    const where = describeDrop(display, { ids, target: target });
    if (r.wip) {
      wipDialog = { wip: r.wip, ids: ids.filter((id) => r.failed.includes(findCard(snap.model, id)?.key)), target };
    } else if (!r.ok) {
      const head = r.moved.length ? `Moved ${r.moved.length} of ${names.length}. ` : '';
      if (!r.error?.blocked && !r.error?.maintenance && !r.error?.identityChanged) toast.error(`${head}${r.failed[0] ?? ''} wasn't moved: ${errorText(r.error) || r.message}`);
      say(`${head}Not moved: ${r.message}`);
    } else if (r.moved.length) {
      say(`Moved ${names.length > 1 ? `${names.length} cards` : names[0]} to ${where}.`);
      if (r.warning) toast.info(r.warning);
    }
    if (refocus) focusCard(ids[0]);
  }

  async function override() {
    const w = wipDialog;
    wipDialog = null;
    if (w) await run(w.ids, w.target, { override: true }, false);
  }

  // Pointer drag: mouse and pen start after a few pixels; touch after a
  // long press (so a swipe still scrolls the board).
  let pending = null;
  let suppressClick = false;
  let raf = 0;
  let last = { x: 0, y: 0 };

  function onPointerDown(e) {
    if (e.button !== 0 || !canMove || drag) return;
    const el = e.target.closest?.('[data-card]');
    if (!el || !el.closest('[data-list]')) return;
    const card = findCard(model, el.dataset.card);
    if (!card) return;
    const rect = el.getBoundingClientRect();
    pending = { card, x: e.clientX, y: e.clientY, dx: e.clientX - rect.left, dy: e.clientY - rect.top, width: rect.width, type: e.pointerType, timer: 0 };
    if (e.pointerType === 'touch') pending.timer = setTimeout(() => pending && startPointer(pending.x, pending.y), 260);
    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp, { once: true });
    window.addEventListener('pointercancel', onPointerCancel, { once: true });
  }

  function startPointer(x, y) {
    const p = pending;
    pending = null;
    if (!p) return;
    clearTimeout(p.timer);
    begin('pointer', p.card, { x, y, dx: p.dx, dy: p.dy, width: p.width });
    window.addEventListener('touchmove', preventTouch, { passive: false });
    document.documentElement.classList.add('board-dragging');
    hit(x, y);
    raf = requestAnimationFrame(autoscroll);
  }

  const preventTouch = (e) => e.preventDefault();

  function onPointerMove(e) {
    last = { x: e.clientX, y: e.clientY };
    if (pending) {
      const far = Math.hypot(e.clientX - pending.x, e.clientY - pending.y) > (pending.type === 'touch' ? 10 : 5);
      if (far && pending.type === 'touch') return endPointer(); // a swipe: let it scroll
      if (far) startPointer(e.clientX, e.clientY);
      return;
    }
    if (drag?.mode !== 'pointer') return;
    drag = { ...drag, x: e.clientX, y: e.clientY };
    hit(e.clientX, e.clientY);
  }

  function onPointerUp() {
    const wasDragging = drag?.mode === 'pointer';
    endPointer();
    if (wasDragging) {
      suppressClick = true;
      setTimeout(() => (suppressClick = false), 0);
      drop();
    }
  }

  function onPointerCancel() {
    endPointer();
    if (drag?.mode === 'pointer') cancel();
  }

  function endPointer() {
    if (pending) clearTimeout(pending.timer);
    pending = null;
    cancelAnimationFrame(raf);
    window.removeEventListener('pointermove', onPointerMove);
    window.removeEventListener('touchmove', preventTouch);
    document.documentElement.classList.remove('board-dragging');
  }
  $effect(() => () => endPointer());

  /** The drop slot under the pointer. */
  function hit(x, y) {
    if (!drag) return;
    const under = document.elementFromPoint(x, y);
    const list = under?.closest('[data-list]') ?? under?.closest('[data-drop]')?.querySelector('[data-list]');
    if (!list) return (drag = { ...drag, target: null });
    const { col, lane } = list.dataset;
    const rect = list.getBoundingClientRect();
    const index = slotAt({ y, top: rect.top, scrollTop: list.scrollTop, rowHeight: rowH, count: shownCards(col, lane, drag.ids).length });
    const t = drag.target;
    if (!t || t.col !== col || t.lane !== lane || t.index !== index) drag = { ...drag, target: { col, lane, index } };
  }

  // Scroll the board (sideways) and the column under the pointer (up and
  // down) while dragging near their edges.
  function autoscroll() {
    if (drag?.mode !== 'pointer') return;
    const edge = 64;
    const speed = (d) => Math.ceil(((edge - d) / edge) * 18);
    let moved = false;
    if (scroller) {
      const r = scroller.getBoundingClientRect();
      if (last.x < r.left + edge && scroller.scrollLeft > 0) (scroller.scrollLeft -= speed(last.x - r.left)), (moved = true);
      else if (last.x > r.right - edge) (scroller.scrollLeft += speed(r.right - last.x)), (moved = true);
      if (lanesOn) {
        if (last.y < r.top + edge && scroller.scrollTop > 0) (scroller.scrollTop -= speed(last.y - r.top)), (moved = true);
        else if (last.y > r.bottom - edge) (scroller.scrollTop += speed(r.bottom - last.y)), (moved = true);
      }
    }
    const list = document.elementFromPoint(last.x, last.y)?.closest('[data-list].virtual');
    if (list) {
      const r = list.getBoundingClientRect();
      if (last.y < r.top + edge) (list.scrollTop -= speed(last.y - r.top)), (moved = true);
      else if (last.y > r.bottom - edge) (list.scrollTop += speed(r.bottom - last.y)), (moved = true);
    }
    if (moved) hit(last.x, last.y);
    raf = requestAnimationFrame(autoscroll);
  }

  // --------------------------------------------------------------- keyboard

  function focusCard(id) {
    if (!id) return;
    focusId = id;
    tick().then(() => {
      const el = document.querySelector(`[data-list] [data-card="${CSS.escape(id)}"]`);
      el?.focus({ preventScroll: true });
      el?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    });
  }

  /** The card next to `card` in a direction, among the shown cards. */
  function neighbour(card, dir) {
    const cols = model.columns.map((c) => c.id);
    const lanes = model.lanes.map((l) => l.id);
    let at = null;
    for (const c of cols) for (const l of lanes) {
      const i = shownCards(c, l).findIndex((x) => x.id === card.id);
      if (i >= 0) at = { c, l, i };
    }
    if (!at) return null;
    const list = (c, l) => shownCards(c, l);
    if (dir === 'up' || dir === 'down') {
      const here = list(at.c, at.l);
      const j = at.i + (dir === 'up' ? -1 : 1);
      if (here[j]) return here[j];
      // Into the next lane's cards of the same column.
      let li = lanes.indexOf(at.l);
      while ((li += dir === 'up' ? -1 : 1) >= 0 && li < lanes.length) {
        const other = list(at.c, lanes[li]);
        if (other.length) return dir === 'up' ? other.at(-1) : other[0];
      }
      return null;
    }
    let ci = cols.indexOf(at.c);
    while ((ci += dir === 'left' ? -1 : 1) >= 0 && ci < cols.length) {
      const other = list(cols[ci], at.l);
      if (other.length) return other[Math.min(at.i, other.length - 1)];
    }
    return null;
  }

  const KEY_DIR = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Home: 'home', End: 'end' };

  /** Keys while a keyboard move is in progress (the board region has focus). */
  function onBoardKey(e) {
    if (drag?.mode !== 'keyboard' || e.altKey || e.metaKey || e.ctrlKey) return;
    const dir = KEY_DIR[e.key];
    if (!dir && ![' ', 'Enter', 'Escape', 'Tab'].includes(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    if (dir) {
      drag = { ...drag, ...step(display, drag, dir) };
      say(describeDrop(display, drag));
      tick().then(() => scroller?.querySelector('.slot')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }));
    } else if (e.key === 'Escape' || e.key === 'Tab') cancel();
    else drop();
  }

  function onCardKey(card, e) {
    if (e.altKey || e.metaKey || e.ctrlKey || drag) return;
    const dir = KEY_DIR[e.key];
    if (dir && dir !== 'home' && dir !== 'end') {
      e.preventDefault();
      const next = neighbour(card, dir);
      if (next) focusCard(next.id);
    } else if (e.key === ' ') {
      e.preventDefault();
      // Not to the board: it would read this Space as the drop.
      e.stopPropagation();
      if (!canMove) return say(meta.canContribute ? 'Changes are paused right now.' : 'You can view this board but not move cards.');
      begin('keyboard', card);
    } else if (e.key === 'x' || e.key === 'X') {
      e.preventDefault();
      e.stopPropagation();
      toggleSelect(card);
    } else if (e.key === 'Escape' && selection.size) {
      e.stopPropagation();
      selection = new Set();
      say('Selection cleared.');
    }
  }

  function onCardClick(card, e) {
    if (suppressClick) return e.preventDefault();
    if (e.metaKey || e.ctrlKey || e.button === 1) return; // new tab
    e.preventDefault();
    focusId = card.id;
    if (e.shiftKey) return toggleSelect(card);
    onopen(card.key);
  }

  // Keep the cursor on a card that still exists; start on the first.
  $effect(() => {
    if (!display) return;
    const all = [...display.cells.values()].flatMap((c) => c.cards);
    if (!all.length) return;
    if (!focusId || !all.some((c) => c.id === focusId)) untrack(() => (focusId = all[0].id));
  });

  $effect(() =>
    registerCommands([
      { id: 'board-select-clear', title: 'Clear card selection', group: 'Board', palette: !!selection.size, keywords: 'deselect', run: () => (selection = new Set()) },
      { id: 'board-density', title: density.value === 'compact' ? 'Show comfortable cards' : 'Show compact cards', group: 'Board', icon: 'layers', keywords: 'density dense size', run: () => density.toggle() },
    ]),
  );

  // --------------------------------------------------------------- display

  function laneUser(lane) {
    return model.board.swimlanes === 'assignee' && lane.id !== 'none' ? (model.lookups.users?.[lane.id] ?? { id: lane.id, display_name: lane.label }) : null;
  }
  const wipText = (c) => (c.max_wip != null ? `${formatCount(c.count)} / ${c.max_wip}` : formatCount(c.count));
  const wipTip = (c) => {
    if (c.max_wip == null && c.min_wip == null) return `${formatCount(c.count)} issues, ${formatPoints(c.points)} points`;
    const rule = `${c.enforce === 'hard' ? 'Hard' : 'Soft'} WIP limit${c.min_wip != null ? `: at least ${c.min_wip}` : ':'}${c.max_wip != null ? `${c.min_wip != null ? ',' : ''} at most ${c.max_wip}` : ''}`;
    const state = { over: 'Over the limit.', at_limit: 'At the limit.', under: 'Under the minimum.', ok: '' }[c.wip] ?? '';
    return `${rule}. ${state} ${formatPoints(c.points)} points.`;
  };

  let collapsed = $state.raw(new Set());
  const toggleLane = (id) => {
    const next = new Set(collapsed);
    next.has(id) ? next.delete(id) : next.add(id);
    collapsed = next;
  };

  const slotFor = (col, lane) => (drag?.target && drag.target.col === col && drag.target.lane === lane ? { index: drag.target.index, cards: drag.mode === 'keyboard' ? drag.cards : [] } : null);
  const blockedCol = $derived(drag ? hardBlocked(drag) : null);
</script>

<div class="visually-hidden" aria-live="assertive" aria-atomic="true">{announce}</div>
<p id={instructionsId} class="visually-hidden">
  {canMove ? 'Press Space to pick up the card, arrow keys to move it, Space to drop, Escape to cancel. ' : ''}Enter opens the issue. X selects it.
</p>

{#if snap.status === 'loading'}
  <div class="board skeleton" aria-busy="true" aria-label="Loading board">
    {#each { length: 4 } as _, i (i)}
      <div class="column"><Skeleton width="120px" height="18px" /><div style="height:12px"></div>{#each { length: 4 - (i % 2) } as _, j (j)}<Skeleton height="{rowH - 8}px" radius="10px" /><div style="height:8px"></div>{/each}</div>
    {/each}
  </div>
{:else if snap.status === 'missing'}
  <EmptyState level={1} icon="search" title="This board doesn't exist">It may have been deleted, or you no longer have access.</EmptyState>
{:else if snap.status === 'invalid'}
  <EmptyState level={1} icon="filter" title="This board's filter has an error">
    {errorText(snap.error)}. A project admin can fix it in the board settings.
  </EmptyState>
{:else if snap.status === 'error'}
  <EmptyState level={1} icon="alert" title="The board didn't load">
    {errorText(snap.error)}
    {#snippet actions()}<Button icon="refresh" onclick={() => store?.load()}>Try again</Button>{/snippet}
  </EmptyState>
{:else if model}
  <QuickFilters {model} {quick} {selection} onclearselection={() => (selection = new Set())} />

  {#if model.board.filter_oql && !model.filterApplied}
    <p class="notice"><Icon name="info" size={14} />This board's query filter is saved but not applied yet: query search isn't available on this server. Showing every issue of the project.</p>
  {/if}
  {#if model.board.kind === 'scrum' && !model.sprints.length}
    <EmptyState level={2} icon="calendar" title="No active sprint">
      Plan a sprint in the backlog, then start it to work on it here.
      {#snippet actions()}{#if backlogHref}<Button href={backlogHref}>Go to the backlog</Button>{/if}{/snippet}
    </EmptyState>
  {:else}
    <!-- The board region takes the keys of a keyboard move while it holds focus (the picked-up cards leave their lists). -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="board" class:lanes={lanesOn} class:dragging={!!drag} bind:this={scroller} role="region" aria-label="Board {model.board.name}" tabindex="-1" style:--row-h="{rowH}px" onpointerdown={onPointerDown} onkeydown={onBoardKey}>
      <div class="heads" style:--cols={model.columns.length}>
        {#each model.columns as c (c.id)}
          <div class="col-head wip-{c.wip}" class:hard={c.enforce === 'hard'} class:blocked={blockedCol?.id === c.id} data-drop>
            <h2 class="col-name">{c.name}</h2>
            <span class="count" {@attach tooltip(wipTip(c))} aria-label={wipTip(c)}>
              {#if c.wip === 'over'}<Icon name="alert" size={12} />{:else if c.enforce === 'hard' && c.max_wip != null}<Icon name="lock" size={11} />{/if}
              {wipText(c)}
            </span>
            {#if c.points}<span class="points">{formatPoints(c.points)} pts</span>{/if}
          </div>
        {/each}
      </div>

      {#each model.lanes as lane (lane.id)}
        {#if lanesOn}
          <button type="button" class="lane-head" aria-expanded={!collapsed.has(lane.id)} onclick={() => toggleLane(lane.id)}>
            <Icon name={collapsed.has(lane.id) ? 'chevron-right' : 'chevron-down'} size={14} />
            {#if laneUser(lane)}<Avatar user={laneUser(lane)} size={20} decorative />{:else if model.board.swimlanes === 'priority'}<PriorityIcon priority={lane.id} size={14} />{:else if model.board.swimlanes === 'type' && model.lookups.types?.[lane.id]}<TypeIcon type={model.lookups.types[lane.id]} size={14} />{/if}
            <span class="lane-label">{lane.label}</span>
            <span class="lane-count">{formatCount(lane.count)} {lane.count === 1 ? 'issue' : 'issues'}{lane.points ? ` · ${formatPoints(lane.points)} pts` : ''}</span>
          </button>
        {/if}
        {#if !collapsed.has(lane.id)}
          <div class="cells" style:--cols={model.columns.length}>
            {#each model.columns as c (c.id)}
              {@const cell = model.cells.get(cellKey(c.id, lane.id))}
              <div class="column" data-drop>
                <CardList
                  cards={shownCards(c.id, lane.id, drag?.ids ?? [])}
                  col={c.id}
                  lane={lane.id}
                  label="{c.name}{lanesOn ? `, ${lane.label}` : ''}"
                  lookups={model.lookups}
                  density={density.value}
                  rowHeight={rowH}
                  virtual={!lanesOn}
                  slot={slotFor(c.id, lane.id)}
                  count={cell?.count ?? 0}
                  hasMore={!!cell?.next}
                  loadingMore={snap.loading.has(cellKey(c.id, lane.id))}
                  onloadmore={() => store?.loadMore(c.id, lane.id)}
                  {selection}
                  {openKey}
                  flash={snap.flash}
                  {focusId}
                  blocked={blockedCol?.id === c.id}
                  describedby={instructionsId}
                  onopen={onCardClick}
                  onkeydown={onCardKey}
                  onfocus={(card) => (focusId = card.id)}
                />
              </div>
            {/each}
          </div>
        {/if}
      {/each}
    </div>
  {/if}
{/if}

{#if drag?.mode === 'pointer' && drag.cards.length}
  <div class="ghost" style:width="{drag.width}px" style:translate="{drag.x - drag.dx}px {drag.y - drag.dy}px" aria-hidden="true">
    <BoardCard card={drag.cards[0]} lookups={model.lookups} density={density.value} ghost />
    {#if drag.cards.length > 1}<span class="stack">{drag.cards.length}</span>{/if}
  </div>
{/if}

<Dialog open={!!wipDialog} title={wipDialog ? `${wipDialog.wip.column} is full` : ''} size="sm" onclose={() => (wipDialog = null)}>
  {#if wipDialog}
    <p>
      {wipDialog.wip.column}{wipDialog.wip.board_id !== model?.board.id ? ` on the board "${wipDialog.wip.board}"` : ''} has a hard limit of
      <strong>{wipDialog.wip.max_wip}</strong> {wipDialog.wip.max_wip === 1 ? 'issue' : 'issues'}, and it already holds {wipDialog.wip.count}.
      Finish or move something out first{wipDialog.wip.can_override ? ', or move anyway as a project admin (recorded in the audit log)' : ''}.
    </p>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (wipDialog = null)}>{wipDialog?.wip.can_override ? 'Cancel' : 'OK'}</Button>
    {#if wipDialog?.wip.can_override}<Button variant="danger" onclick={override}>Move anyway</Button>{/if}
  {/snippet}
</Dialog>

<style>
  .notice {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0 0 var(--space-3);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .board {
    --col-w: 288px;
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding-bottom: var(--space-3);
    scrollbar-width: thin;
  }
  /* During a keyboard move the board holds focus; the lifted card in the slot shows where. */
  .board:focus {
    outline: none;
  }
  .board:not(.lanes) {
    display: flex;
    flex-direction: column;
  }
  .board:not(.lanes) .cells {
    flex: 1;
    min-height: 0;
  }
  .board:not(.lanes) .column {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .heads,
  .cells {
    display: grid;
    grid-template-columns: repeat(var(--cols), var(--col-w));
    gap: var(--space-3);
    width: max-content;
  }
  .heads {
    position: sticky;
    top: 0;
    z-index: 2;
    background: var(--bg);
    padding-bottom: var(--space-2);
  }
  .column {
    padding: var(--space-2) 0;
    border-radius: var(--radius-lg);
    background: color-mix(in srgb, var(--surface-2) 55%, transparent);
  }
  .skeleton {
    display: flex;
    gap: var(--space-3);
  }
  .skeleton .column {
    width: var(--col-w);
    padding: var(--space-3);
  }
  .col-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    border-top: 3px solid var(--border-strong);
    background: var(--surface);
  }
  .col-name {
    flex: 1;
    min-width: 0;
    margin: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .count {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 7px;
    border-radius: var(--radius-full);
    background: var(--surface-2);
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .points {
    color: var(--text-faint);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .wip-at_limit .count {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .wip-over {
    border-top-color: var(--warn);
  }
  .wip-over .count {
    background: var(--warn-soft);
    color: var(--warn);
    font-weight: var(--weight-semibold);
  }
  .wip-over.hard,
  .col-head.blocked {
    border-top-color: var(--danger);
  }
  .wip-over.hard .count,
  .col-head.blocked .count {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .wip-under .count {
    background: var(--info-soft);
    color: var(--info);
  }
  .lane-head {
    position: sticky;
    left: 0;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    width: min(100%, 100vw);
    margin: var(--space-3) 0 var(--space-2);
    padding: var(--space-1) var(--space-1);
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }
  .lane-label {
    font-weight: var(--weight-semibold);
  }
  .lane-count {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .ghost {
    position: fixed;
    top: 0;
    left: 0;
    z-index: var(--z-popover);
    pointer-events: none;
  }
  .ghost .stack {
    position: absolute;
    top: -8px;
    right: -8px;
    min-width: 22px;
    height: 22px;
    padding: 0 6px;
    border-radius: var(--radius-full);
    background: var(--accent-solid);
    color: var(--on-accent);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    line-height: 22px;
    text-align: center;
  }
  :global(html.board-dragging),
  :global(html.board-dragging *) {
    cursor: grabbing !important;
    user-select: none;
  }
  @media (max-width: 720px) {
    .board {
      --col-w: min(82vw, 300px);
    }
  }
</style>
