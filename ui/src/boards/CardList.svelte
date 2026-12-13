<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The cards of one board cell (a column, or a column within a swimlane).
  // Short lists flow naturally: each card is as tall as its content. Long
  // ones (`virtual`) use fixed-height rows positioned absolutely, and only
  // those in view are mounted; the focused card and the drop slot always
  // stay mounted. Either way a drop slot opening up slides the cards below
  // it. More cards load as you near the end (and from the button, for
  // keyboards and screen readers). `scroll`: the list scrolls by itself.
  import { untrack } from 'svelte';
  import { flip } from 'svelte/animate';
  import BoardCard from './BoardCard.svelte';
  import Spinner from '../components/Spinner.svelte';
  import { visibleRows } from '../lib/board/virtual.js';
  import { formatCount } from '../lib/format.js';

  /**
   * @type {{ cards: any[], col: string, lane: string, label: string, lookups: any, density: 'comfortable'|'compact',
   *          rowHeight: number, virtual?: boolean, scroll?: boolean, slot?: { index: number, cards: any[], height?: number } | null, count: number,
   *          hasMore: boolean, loadingMore: boolean, onloadmore: () => void, selection: Set<string>, openKey: string|null,
   *          flash: Set<string>, focusId: string|null, blocked?: boolean, describedby?: string, emptyText?: string, movable?: boolean,
   *          onopen: (card: any, e: MouseEvent) => void, onkeydown: (card: any, e: KeyboardEvent) => void, onfocus: (card: any) => void }}
   */
  let {
    cards,
    col,
    lane,
    label,
    lookups,
    density,
    rowHeight,
    virtual = false,
    scroll = false,
    slot = null,
    count,
    hasMore,
    loadingMore,
    onloadmore,
    selection,
    openKey,
    flash,
    focusId,
    blocked = false,
    describedby,
    emptyText = '',
    movable = true,
    onopen,
    onkeydown,
    onfocus,
  } = $props();

  /** @type {HTMLElement} */ let list = $state();
  /** @type {HTMLElement} */ let footer = $state();
  let scrollTop = $state(0);
  let viewport = $state(0);

  const rows = $derived(cards.length + (slot ? 1 : 0));
  const focusRow = $derived.by(() => {
    const i = focusId ? cards.findIndex((c) => c.id === focusId) : -1;
    return i < 0 ? -1 : slot && i >= slot.index ? i + 1 : i;
  });
  const shown = $derived(
    virtual
      ? visibleRows({ scrollTop, viewport, rowHeight, count: rows, overscan: 6, pinned: [focusRow, slot?.index ?? -1] }).indices
      : Array.from({ length: rows }, (_, i) => i),
  );
  /** Row r: the slot, or a card. */
  const items = $derived(
    shown.map((r) => {
      if (slot && r === slot.index) return { r, slot: true, key: 'slot' };
      const card = cards[slot && r > slot.index ? r - 1 : r];
      return { r, card, key: card.id };
    }),
  );

  $effect(() => {
    if (!list || !virtual) return;
    const ro = new ResizeObserver(() => (viewport = list.clientHeight));
    ro.observe(list);
    return () => ro.disconnect();
  });

  // Load more as the end comes into view.
  $effect(() => {
    if (!footer || !hasMore) return;
    const io = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && untrack(() => !loadingMore && onloadmore()), { root: virtual || scroll ? list : null, rootMargin: '600px' });
    io.observe(footer);
    return () => io.disconnect();
  });

  const motion = () => (matchMedia?.('(prefers-reduced-motion: reduce)').matches ? 0 : 160);
</script>

<div
  class="list"
  class:virtual
  class:scroll
  class:blocked
  class:empty={!rows}
  bind:this={list}
  data-list
  data-col={col}
  data-lane={lane}
  role="list"
  aria-label={label}
  onscroll={() => (scrollTop = list.scrollTop)}
>
  {#if !rows && emptyText}<p class="empty-hint">{emptyText}</p>{/if}
  {#snippet cardOf(card)}
    <BoardCard
      {card}
      {lookups}
      {density}
      {describedby}
      {movable}
      fixed={virtual}
      selected={selection.has(card.id)}
      open={openKey === card.key}
      flash={flash.has(card.id)}
      tabindex={focusId === card.id ? 0 : -1}
      onopen={(e) => onopen(card, e)}
      onkeydown={(e) => onkeydown(card, e)}
      onfocus={() => onfocus(card)}
    />
  {/snippet}
  {#snippet slotBox()}
    <div class="slot" class:has-cards={slot.cards.length} style:height={slot.cards.length ? undefined : `${virtual ? rowHeight - 8 : (slot.height ?? 64)}px`}>
      {#if slot.cards.length}
        <BoardCard card={slot.cards[0]} {lookups} {density} fixed={virtual} lifted tabindex={-1} />
        {#if slot.cards.length > 1}<span class="stack" aria-hidden="true">{slot.cards.length}</span>{/if}
      {/if}
    </div>
  {/snippet}
  {#if virtual}
    <div class="rows" style:height="{rows * rowHeight}px">
      {#each items as it (it.key)}
        <div class="row" role="listitem" style:translate="0 {it.r * rowHeight}px" style:height="{rowHeight}px">
          {#if it.slot}{@render slotBox()}{:else}{@render cardOf(it.card)}{/if}
        </div>
      {/each}
    </div>
  {:else}
    <div class="flow">
      {#each items as it (it.key)}
        <div class="item" role="listitem" animate:flip={{ duration: motion }}>
          {#if it.slot}{@render slotBox()}{:else}{@render cardOf(it.card)}{/if}
        </div>
      {/each}
    </div>
  {/if}
  {#if hasMore}
    <div class="more" bind:this={footer}>
      {#if loadingMore}
        <Spinner size={16} label="Loading more cards" />
      {:else}
        <button type="button" class="more-btn" onclick={onloadmore}>Show more ({formatCount(count - cards.length)} not loaded)</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .list {
    position: relative;
    min-height: 56px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-md);
    transition: background var(--dur-1) var(--ease-out);
  }
  .list.virtual,
  .list.scroll {
    overflow-x: hidden;
    overflow-y: auto;
    overscroll-behavior: contain;
    flex: 1;
    min-height: 0;
    scrollbar-width: thin;
  }
  .flow {
    display: grid;
    /* One track as wide as the column: a card's content (labels, avatar) never widens it past the edge. */
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
    padding-bottom: 8px;
  }
  .list.blocked {
    background: color-mix(in srgb, var(--danger) 7%, transparent);
  }
  .rows {
    position: relative;
  }
  .empty-hint {
    margin: 0;
    padding: var(--space-4);
    border: 1.5px dashed var(--border-strong);
    border-radius: var(--radius-md);
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-align: center;
  }
  .row {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    transition: translate var(--dur-2) var(--ease-out);
  }
  .slot {
    position: relative;
    border: 1.5px dashed color-mix(in srgb, var(--accent) 70%, transparent);
    border-radius: var(--radius-md);
    background: color-mix(in srgb, var(--accent) 7%, transparent);
  }
  .slot.has-cards {
    border: none;
    background: none;
  }
  .stack {
    position: absolute;
    top: -8px;
    right: -6px;
    min-width: 20px;
    height: 20px;
    padding: 0 6px;
    border-radius: var(--radius-full);
    background: var(--accent-solid);
    color: var(--on-accent);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    line-height: 20px;
    text-align: center;
  }
  .more {
    display: flex;
    justify-content: center;
    padding: var(--space-2) 0 var(--space-3);
  }
  .more-btn {
    padding: var(--space-1) var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .more-btn:hover {
    color: var(--text);
    background: var(--surface-2);
  }
  @media (prefers-reduced-motion: reduce) {
    .row,
    .list {
      transition: none;
    }
  }
</style>
