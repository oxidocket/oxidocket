<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One card on the board. A link to the issue (middle-click opens a tab;
  // a plain click opens the side panel), focusable for keyboard moves.
  // Fixed height per density: the column virtualizes and hit-tests by row.
  import Avatar from '../components/Avatar.svelte';
  import PriorityIcon from '../issues/PriorityIcon.svelte';
  import TypeIcon from '../issues/TypeIcon.svelte';
  import { tooltip } from '../lib/tooltip.js';
  import { countWrapped } from '../lib/board/chips.js';

  /**
   * @type {{ card: any, lookups: any, density: 'comfortable'|'compact', selected?: boolean, open?: boolean,
   *          flash?: boolean, lifted?: boolean, ghost?: boolean, fixed?: boolean, tabindex?: number, describedby?: string, movable?: boolean,
   *          onopen?: (e: MouseEvent) => void, onkeydown?: (e: KeyboardEvent) => void, onfocus?: () => void }}
   */
  let { card, lookups, density, selected = false, open = false, flash = false, lifted = false, ghost = false, fixed = false, tabindex = -1, describedby, movable = true, onopen, onkeydown, onfocus } = $props();

  /** Label chips that didn't fit (shown as "+N"). */
  let hidden = $state(0);
  const type = $derived(lookups.types?.[card.type_id] ?? { name: 'Issue', icon: 'ticket', color: 'var(--text-muted)' });
  const user = $derived(card.assignee_id ? (lookups.users?.[card.assignee_id] ?? { id: card.assignee_id, display_name: 'Someone' }) : null);
  const parent = $derived(card.parent_id ? lookups.parents?.[card.parent_id] : null);
  const label = $derived(
    [`${card.key}: ${card.summary}`, type.name, `${card.priority} priority`, user ? `assigned to ${user.display_name || user.username}` : 'unassigned', card.labels.length ? `labels ${card.labels.join(', ')}` : null, card.estimate != null ? `${card.estimate} ${card.estimate === 1 ? 'point' : 'points'}` : null, selected ? 'selected' : null]
      .filter(Boolean)
      .join(', '),
  );
</script>

<a
  class="card {density}"
  class:selected
  class:open
  class:flash
  class:lifted
  class:ghost
  class:fixed
  class:movable
  href="/issues/{encodeURIComponent(card.key)}"
  data-card={card.id}
  {tabindex}
  aria-label={label}
  aria-describedby={describedby}
  aria-roledescription={movable ? 'draggable card' : undefined}
  aria-current={open ? 'true' : undefined}
  draggable="false"
  onclick={onopen}
  {onkeydown}
  {onfocus}
>
  {#if density === 'compact'}
    <span class="row">
      <TypeIcon {type} size={14} />
      <span class="key mono">{card.key}</span>
      <span class="summary one">{card.summary}</span>
      <PriorityIcon priority={card.priority} size={14} />
      {#if user}<Avatar {user} size={20} decorative />{/if}
    </span>
  {:else}
    <span class="summary two">{card.summary}</span>
    <span class="meta">
      <TypeIcon {type} size={14} />
      <span class="key mono">{card.key}</span>
      <PriorityIcon priority={card.priority} size={14} />
      <!-- Whole chips only: ones that don't fit wrap out of sight and "+N" says how many (the tooltip and the card's name list every label). -->
      <span class="tags" {@attach tooltip(card.labels.length ? `Labels: ${card.labels.join(', ')}` : '')} {@attach countWrapped((n) => (hidden = n))}>
        {#if parent}<span class="chip parent" data-label {@attach tooltip(`${parent.key} ${parent.summary}`)}>{parent.key}</span>{/if}
        {#each card.labels as l (l)}<span class="chip" data-label>{l}</span>{/each}
      </span>
      {#if hidden}<span class="chip more" aria-hidden="true">+{hidden}</span>{/if}
      {#if card.estimate != null}<span class="points" title="Story points">{card.estimate}</span>{/if}
      {#if user}<Avatar {user} size={22} decorative />{/if}
    </span>
  {/if}
</a>

<style>
  /* Cards are as tall as their content; in long (virtualized) columns they
     have a fixed height, the title keeping room for two lines. */
  .card {
    display: flex;
    flex-direction: column;
    justify-content: flex-start;
    gap: var(--space-2);
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-2-5) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface);
    color: var(--text);
    text-decoration: none;
    box-shadow: var(--shadow-1);
    cursor: pointer;
    user-select: none;
    -webkit-touch-callout: none;
    touch-action: manipulation;
    transition:
      border-color var(--dur-1) var(--ease-out),
      box-shadow var(--dur-1) var(--ease-out),
      background var(--dur-1) var(--ease-out);
  }
  .card.movable {
    cursor: grab;
  }
  .card.comfortable.fixed {
    height: 96px;
  }
  .card.fixed .summary.two {
    min-height: calc(2 * 1.35em);
  }
  .card.compact {
    height: 40px;
    justify-content: center;
    padding: 0 var(--space-2-5);
  }
  .card:hover {
    border-color: var(--border-strong);
  }
  .card:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .card.selected {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 9%, var(--surface));
  }
  .card.open {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .card.lifted {
    cursor: grabbing;
    border-color: var(--accent);
    box-shadow: var(--shadow-3);
    rotate: -1.2deg;
  }
  .card.ghost {
    box-shadow: var(--shadow-3);
    rotate: 2deg;
    cursor: grabbing;
  }
  .card.flash {
    animation: flash 1.6s var(--ease-out);
  }
  @keyframes flash {
    0%,
    30% {
      border-color: var(--info);
      box-shadow: 0 0 0 3px color-mix(in srgb, var(--info) 30%, transparent);
    }
  }
  .row,
  .meta {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    min-width: 0;
    overflow: hidden;
  }
  .key {
    flex: none;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .summary {
    font-size: var(--text-sm);
    line-height: 1.35;
    overflow: hidden;
    min-width: 0;
  }
  .summary.one {
    flex: 1;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .summary.two {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }
  .tags {
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    gap: 4px;
    min-width: 0;
    /* One row of whole chips; the rest wrap below and are hidden. */
    height: 18px;
    overflow: hidden;
  }
  .chip {
    flex: none;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 1px 6px;
    border-radius: var(--radius-full);
    background: var(--surface-2);
    color: var(--text-muted);
    font-size: 11px;
    line-height: 16px;
  }
  .chip.more {
    color: var(--text);
  }
  .chip.parent {
    font-family: var(--font-mono);
  }
  .points {
    flex: none;
    min-width: 20px;
    padding: 0 5px;
    border-radius: var(--radius-full);
    background: var(--surface-2);
    color: var(--text-muted);
    font-size: 11px;
    line-height: 18px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  @media (prefers-reduced-motion: reduce) {
    .card {
      transition: none;
    }
    .card.flash {
      animation: none;
      border-color: var(--info);
    }
    .card.lifted,
    .card.ghost {
      rotate: none;
    }
  }
</style>
