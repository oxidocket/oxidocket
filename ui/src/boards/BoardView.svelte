<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The board: columns × swimlanes of cards, live, with drag and drop by
  // pointer and keyboard (see dragSurface.svelte.js). Board logic lives in
  // lib/board (tested); this component draws it and turns drops into moves.
  import { untrack } from 'svelte';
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
  import { createBoardStore, viewCache } from '../lib/board/store.js';
  import { allowedColumns, cellKey, filterModel, findCard, toModelTarget } from '../lib/board/model.js';
  import { describeDrop } from '../lib/board/keyboardDrag.js';
  import { createWipNotices, moveToastText, planUndo, undoSkippedText, undoTargets } from '../lib/board/wipNotice.js';
  import { matchesQuick, parseQuick } from '../lib/board/quickFilters.js';
  import { useVirtual } from '../lib/board/virtual.js';
  import { formatCount, formatPoints } from '../lib/format.js';
  import { tooltip } from '../lib/tooltip.js';
  import { live } from '../state/live.svelte.js';
  import { nav } from '../state/nav.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { dismiss, toast, toasts } from '../state/toasts.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { errorText } from '../state/issues.svelte.js';
  import { density, ROW_HEIGHT } from './density.svelte.js';
  import { DragSurface } from './dragSurface.svelte.js';

  /**
   * @type {{ boardId: string, sprintId?: string|null, meta: any, projectId: string, openKey: string|null,
   *          backlogHref?: string, onopen: (key: string) => void, onstate?: (snap: any) => void }}
   */
  let { boardId, sprintId = null, meta, projectId, openKey, backlogHref, onopen, onstate } = $props();

  let snap = $state.raw({ status: 'loading', model: null, error: null, loading: new Set(), flash: new Set() });
  /** @type {ReturnType<typeof createBoardStore>|null} */ let store = null;
  const me = $derived(session.user?.id ?? null);

  $effect(() => {
    const s = createBoardStore({ api, boardId, sprintId, me: untrack(() => me), cache: viewCache, onChange: (v) => (snap = v) });
    store = s;
    // A board seen recently shows at once (then revalidates with its ETag).
    snap = s.snapshot;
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
  const instructionsId = `board-help-${Math.random().toString(36).slice(2, 8)}`;

  const surface = new DragSurface({
    display: () => display,
    findCard: (id) => findCard(model, id),
    canMove: () => canMove,
    lockedMessage: () => (meta.canContribute ? 'Changes are paused right now.' : 'You can view this board but not move cards.'),
    rowHeight: () => rowH,
    hold: () => store?.hold(),
    release: () => store?.release(),
    open: (card) => onopen(card.key),
    allowed: (cards) => allowedColumns(model, cards, meta.restricted ? (s) => meta.targets(s).map((x) => x.id) : null),
    drop: (ids, shownTarget) => {
      const target = toModelTarget(model, display, shownTarget, ids);
      const blocked = hardBlocked(ids, target);
      if (!blocked) return run(ids, target, {});
      wipDialog = {
        wip: { column: blocked.name, board: model.board.name, board_id: model.board.id, count: blocked.count, max_wip: blocked.max_wip, can_override: meta.isAdmin },
        ids,
        target,
      };
      surface.say(`${blocked.name} is at its limit of ${blocked.max_wip}. Not moved.`);
    },
  });
  $effect(() => () => surface.destroy());
  $effect(() => {
    void display;
    untrack(() => surface.syncFocus());
  });

  /** Would this drop break this board's hard WIP limit (before asking the server)? */
  function hardBlocked(ids, target) {
    if (!target) return null;
    const col = model.columns.find((c) => c.id === target.col);
    if (!col || col.enforce !== 'hard' || col.max_wip == null) return null;
    const arriving = ids.filter((id) => !col.status_ids.includes(findCard(model, id)?.status_id)).length;
    return arriving && col.count + arriving > col.max_wip ? col : null;
  }

  let wipDialog = $state(null);
  // The card the refused move was for: focus goes back to it when the dialog closes.
  let wipCard = null;
  $effect(() => {
    if (wipDialog) wipCard = wipDialog.ids[0];
  });
  const wipReturn = () => (wipCard ? document.querySelector(`[data-list] [data-card="${CSS.escape(wipCard)}"]`) : null);
  // Every move offers Undo; the first move past a column's soft limit in this
  // session also says so (the column header shows it after that).
  const wipNotices = createWipNotices();

  async function run(ids, target, opts) {
    if (!store) return;
    const names = ids.map((id) => findCard(model, id)?.key).filter(Boolean);
    const back = undoTargets(snap.model, ids);
    const r = await store.move(ids, target, opts);
    if (r.wip) {
      wipDialog = { wip: r.wip, ids: ids.filter((id) => r.failed.includes(findCard(snap.model, id)?.key)), target };
    } else if (!r.ok) {
      const head = r.moved.length ? `Moved ${r.moved.length} of ${names.length}. ` : '';
      if (!r.error?.blocked && !r.error?.maintenance && !r.error?.identityChanged) toast.error(`${head}${r.failed[0] ?? ''} wasn't moved: ${r.message.charAt(0).toUpperCase()}${r.message.slice(1)}`);
      surface.say(`${head}Not moved: ${r.message}`);
    } else if (r.moved.length) {
      surface.say(`Moved ${names.length > 1 ? `${names.length} cards` : names[0]} to ${describeDrop(snap.model, { ids, target })}.`);
      const notice = wipNotices.take(r.wipWarning);
      // Moves made by Undo itself offer no Undo of their own.
      if (!opts?.undoing) {
        if (undoable) dismiss(undoable.toast);
        const move = { back, after: undoTargets(snap.model, ids), toast: 0 };
        move.toast = toast.info(moveToastText(names, notice), { action: { label: 'Undo', run: () => undo(move) } });
        undoable = move;
      } else if (notice) toast.info(notice);
    }
  }

  /** The last move whose notice (with Undo) is showing: `z` undoes it. */
  let undoable = $state.raw(null);
  const canUndo = $derived(!!undoable && toasts.items.some((t) => t.id === undoable.toast));

  /**
   * Put moved cards back where they were. A card someone else has moved
   * since stays where they put it: Undo never overwrites their move.
   */
  async function undo(move) {
    if (undoable === move) undoable = null;
    dismiss(move.toast);
    const { replay, skipped } = planUndo(snap.model, move.back, move.after);
    for (const b of replay) await run(b.ids, b.target, { undoing: true });
    if (skipped.length) {
      const text = undoSkippedText(skipped);
      toast.info(text);
      surface.say(text);
    } else if (replay.length) {
      surface.say(`Undone: ${replay.map((b) => b.key).join(', ')} moved back.`);
    }
  }

  async function override() {
    const w = wipDialog;
    wipDialog = null;
    if (w) await run(w.ids, w.target, { override: true });
  }

  $effect(() =>
    registerCommands([
      ...(canUndo ? [{ id: 'board-undo', title: 'Undo the last move', group: 'Board', keys: 'z', icon: 'history', keywords: 'revert back', run: () => undoable && undo(undoable) }] : []),
      { id: 'board-select-clear', title: 'Clear card selection', group: 'Board', palette: !!surface.selection.size, keywords: 'deselect', run: surface.clearSelection },
      // Documented in the ? overlay; the cards handle these keys themselves. Moving keys only for people who can move cards.
      { id: 'board-arrows', title: canMove ? 'Move between cards, or move a picked-up card' : 'Move between cards', group: 'Board', keys: 'arrowdown', palette: false, bind: false, run: () => {} },
      { id: 'board-open', title: 'Open the issue', group: 'Board', keys: 'enter', palette: false, bind: false, run: () => {} },
      ...(canMove
        ? [
            { id: 'board-move', title: 'Pick up the card, then drop it', group: 'Board', keys: 'space', palette: false, bind: false, run: () => {} },
            { id: 'board-select', title: 'Select the card (to move several)', group: 'Board', keys: 'x', palette: false, bind: false, run: () => {} },
            { id: 'board-cancel', title: 'Cancel a move or clear the selection', group: 'Board', keys: 'escape', palette: false, bind: false, run: () => {} },
          ]
        : []),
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

  const drag = $derived(surface.drag);
  const blockedCol = $derived(drag?.target ? hardBlocked(drag.ids, toModelTarget(model, display, drag.target, drag.ids)) : null);
</script>

<div class="visually-hidden" aria-live="assertive" aria-atomic="true">{surface.announce}</div>
<p id={instructionsId} class="visually-hidden">
  {canMove ? 'Press Space to pick up the card, arrow keys to move it, Space to drop, Escape to cancel. X selects it, to move several. ' : ''}Enter opens the issue.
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
  <QuickFilters {model} {quick} selection={surface.selection} onclearselection={surface.clearSelection} />

  {#if model.board.kind === 'scrum' && !model.sprints.length}
    <EmptyState level={2} icon="calendar" title="No active sprint">
      Plan a sprint in the backlog, then start it to work on it here.
      {#snippet actions()}{#if backlogHref}<Button href={backlogHref}>Go to the backlog</Button>{/if}{/snippet}
    </EmptyState>
  {:else}
    <!-- The board region takes the keys of a keyboard move while it holds focus (the picked-up cards leave their lists). -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="board" class:lanes={lanesOn} class:dragging={!!drag} bind:this={surface.root} role="region" aria-label="Board {model.board.name}" tabindex="-1" style:--row-h="{rowH}px" onpointerdown={surface.pointer.pointerdown} onkeydown={surface.onRootKey}>
      <div class="heads" style:--cols={model.columns.length}>
        {#each model.columns as c (c.id)}
          <div class="col-head wip-{c.wip}" class:hard={c.enforce === 'hard'} class:blocked={blockedCol?.id === c.id} class:disallowed={drag?.allowed && !drag.allowed.has(c.id)} data-drop>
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
              <div class="column" class:disallowed={drag?.allowed && !drag.allowed.has(c.id)} data-drop>
                <CardList
                  cards={surface.shownCards(c.id, lane.id, drag?.ids ?? [])}
                  col={c.id}
                  lane={lane.id}
                  label="{c.name}{lanesOn ? `, ${lane.label}` : ''}"
                  lookups={model.lookups}
                  density={density.value}
                  rowHeight={rowH}
                  virtual={!lanesOn && useVirtual(cell?.cards.length ?? 0)}
                  scroll={!lanesOn}
                  slot={surface.slotFor(c.id, lane.id)}
                  count={cell?.count ?? 0}
                  hasMore={!!cell?.next}
                  loadingMore={snap.loading.has(cellKey(c.id, lane.id))}
                  onloadmore={() => store?.loadMore(c.id, lane.id)}
                  selection={surface.selection}
                  {openKey}
                  flash={snap.flash}
                  focusId={surface.focusId}
                  blocked={blockedCol?.id === c.id}
                  describedby={instructionsId}
                  movable={canMove}
                  onopen={surface.onCardClick}
                  onkeydown={surface.onCardKey}
                  onfocus={surface.onCardFocus}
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

<Dialog open={!!wipDialog} title={wipDialog ? (wipDialog.wip.board_id !== model?.board.id ? `${wipDialog.wip.column} on ${wipDialog.wip.board} is full` : `${wipDialog.wip.column} is full`) : ''} size="sm" onclose={() => (wipDialog = null)} returnFocus={wipReturn}>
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
  .board {
    /* Columns share the width, down to this minimum; then the board scrolls sideways. */
    --col-w: 264px;
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding-bottom: var(--space-3);
    scrollbar-width: thin;
    /* The columns scroll sideways in here: their width must not widen the page (phones). */
    contain: inline-size;
  }
  /* During a keyboard move the board holds focus; the lifted card in the slot shows where. */
  .board:focus {
    outline: none;
  }
  /* Swimlanes: a cell is as tall as its own cards (an empty one stays small). */
  .board.lanes .cells {
    align-items: start;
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
    grid-template-columns: repeat(var(--cols), minmax(var(--col-w), 340px));
    gap: var(--space-3);
    min-width: calc(var(--cols) * var(--col-w) + (var(--cols) - 1) * var(--space-3));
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
  /* During a drag: columns the workflow doesn't allow these cards into. */
  .disallowed {
    opacity: 0.4;
    transition: opacity var(--dur-2) var(--ease-out);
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
