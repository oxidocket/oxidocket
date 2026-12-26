<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Search and filters for the issue list. Every change goes into the URL
  // (see lib/issueFilters.js), so a filtered view can be shared or bookmarked.
  import Icon from '../../components/Icon.svelte';
  import Menu from '../../components/Menu.svelte';
  import Kbd from '../../components/Kbd.svelte';
  import PickButton from '../PickButton.svelte';
  import { activeCount, CATEGORIES, emptyFilters, ORDERS } from '../../lib/issueFilters.js';
  import { safeColor } from '../../lib/format.js';
  import { issueStore } from '../../state/issues.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { typeItems, labelItems, validLabel } from '../pickerItems.js';

  /** @type {{ filters: import('../../lib/issueFilters.js').Filters, meta: any, onchange: (f: any) => void }} */
  let { filters, meta, onchange } = $props();

  let text = $state('');
  /** @type {HTMLInputElement} */ let input = $state();
  let timer;

  // Follow the URL (back/forward, "Clear filters") unless the user is typing.
  $effect(() => {
    const q = filters.q;
    if (document.activeElement !== input) text = q;
  });

  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(() => onchange({ ...filters, q: text }), 250);
  }
  // The words are for this project; the bar stays when someone goes to another.
  $effect(() => {
    meta.key;
    return () => clearTimeout(timer);
  });

  export function focusSearch() {
    input?.focus();
    input?.select();
  }

  const set = (key, value) => onchange({ ...filters, [key]: value });

  // Status: whole categories first, then individual statuses.
  const statusOptions = $derived([
    ...CATEGORIES.map((c) => ({ id: `cat:${c.id}`, label: `Any ${c.label.toLowerCase()}`, icon: 'layers' })),
    ...meta.statuses.map((s) => ({ id: `st:${s.id}`, label: s.name, dot: safeColor(s.color, s.id) })),
  ]);
  const statusValue = $derived([...filters.category.map((c) => `cat:${c}`), ...filters.status.map((s) => `st:${s}`)]);
  function setStatus(values) {
    onchange({ ...filters, category: values.filter((v) => v.startsWith('cat:')).map((v) => v.slice(4)), status: values.filter((v) => v.startsWith('st:')).map((v) => v.slice(3)) });
  }

  const assigneeOptions = $derived([
    { id: 'me', label: 'Me', user: session.user, hint: 'you' },
    { id: 'unassigned', label: 'Unassigned', user: null },
    ...meta.assignable.filter((u) => u.id !== session.user?.id).map((u) => ({ id: u.id, label: u.display_name || u.username, user: u, hint: u.username })),
  ]);

  const nameOf = (list, id) => list.find((x) => x.id === id)?.label ?? 'unknown';
  function summary(list, ids, noun) {
    if (!ids.length) return noun;
    return ids.length === 1 ? nameOf(list, ids[0]) : `${noun}: ${ids.length}`;
  }

  const mine = $derived(filters.assignee.length === 1 && filters.assignee[0] === 'me');
  const count = $derived(activeCount(filters));
  const order = $derived(ORDERS.find((o) => o.id === filters.order) ?? ORDERS[0]);
</script>

<div class="filters">
<div class="bar" role="search" aria-label="Filter issues">
  <label class="search">
    <Icon name="search" size={16} />
    <span class="visually-hidden">Search issues</span>
    <input
      bind:this={input}
      bind:value={text}
      type="search"
      placeholder="Search issues"
      oninput={onInput}
      onkeydown={(e) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          if (text) {
            text = '';
            set('q', '');
          } else input.blur();
        } else if (e.key === 'Enter') {
          clearTimeout(timer);
          set('q', text);
        }
      }}
    />
    {#if !text}<span class="kbd"><Kbd keys="f" subtle /></span>{/if}
  </label>

  <div class="chips">
    <button type="button" class="chip toggle" aria-pressed={mine} onclick={() => set('assignee', mine ? [] : ['me'])}>
      <Icon name="user" size={15} />Assigned to me
    </button>
    <PickButton variant="chip" label="Filter by status" multi live items={statusOptions} value={statusValue} onselect={setStatus}>
      <span class:on={statusValue.length}>{summary(statusOptions, statusValue, 'Status')}</span><Icon name="chevron-down" size={14} />
    </PickButton>
    <PickButton variant="chip" label="Filter by assignee" multi live items={assigneeOptions} value={filters.assignee} onselect={(v) => set('assignee', v)}>
      <span class:on={filters.assignee.length && !mine}>{mine ? 'Assignee' : summary(assigneeOptions, filters.assignee, 'Assignee')}</span><Icon name="chevron-down" size={14} />
    </PickButton>
    <PickButton variant="chip" label="Filter by type" multi live items={typeItems(meta.types)} value={filters.type} onselect={(v) => set('type', v)}>
      <span class:on={filters.type.length}>{summary(typeItems(meta.types), filters.type, 'Type')}</span><Icon name="chevron-down" size={14} />
    </PickButton>
    <PickButton
      variant="chip"
      label="Filter by label"
      multi
      live
      items={labelItems([...new Set([...issueStore.knownLabels(), ...filters.label])])}
      value={filters.label}
      create={(t) => (validLabel(t) ? { id: t, label: t } : null)}
      emptyText="Type a label"
      onselect={(v) => set('label', v)}
    >
      <span class:on={filters.label.length}>{filters.label.length === 1 ? filters.label[0] : filters.label.length ? `Labels: ${filters.label.length}` : 'Label'}</span><Icon name="chevron-down" size={14} />
    </PickButton>
    {#if count}
      <button type="button" class="clear" onclick={() => onchange({ ...emptyFilters(), order: filters.order })}>Clear filters</button>
    {/if}
  </div>

  <div class="sort">
    <Menu
      label="Sort issues"
      items={ORDERS.map((o) => ({ label: o.label, checked: o.id === filters.order, onSelect: () => set('order', o.id) }))}
      placement="bottom-end"
      width={200}
    >
      {#snippet trigger()}<span class="chip"><Icon name="sort" size={15} />{order.label}</span>{/snippet}
    </Menu>
  </div>
</div>
</div>

<style>
  /* Search | filters (wrapping among themselves) | sort, so Sort never drops
     onto a line of its own. Narrow (beside the issue panel, phones): search and
     sort share the first row, filters wrap below. */
  .filters {
    container-type: inline-size;
    margin-bottom: var(--space-3);
  }
  .bar {
    display: grid;
    grid-template-columns: minmax(200px, 300px) minmax(0, 1fr) auto;
    grid-template-areas: 'search chips sort';
    align-items: start;
    gap: var(--space-2) var(--space-3);
  }
  .search {
    grid-area: search;
  }
  .chips {
    grid-area: chips;
  }
  .sort {
    grid-area: sort;
  }
  @container (max-width: 760px) {
    .bar {
      grid-template-columns: minmax(0, 1fr) auto;
      grid-template-areas: 'search sort' 'chips chips';
    }
  }
  .search {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    height: 34px;
    padding: 0 var(--space-2-5);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text-muted);
  }
  .search:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .search input {
    flex: 1;
    min-width: 0;
    height: 100%;
    border: 0;
    background: none;
    color: var(--text);
  }
  .search input:focus-visible {
    outline: none;
  }
  .kbd {
    display: inline-flex;
  }
  .chips {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1-5);
  }
  .chips :global(.pick.chip),
  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    height: 30px;
    padding: 0 var(--space-2-5);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-full);
    background: var(--surface);
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    cursor: pointer;
    white-space: nowrap;
  }
  .chips :global(.pick.chip:hover),
  .chip:hover {
    color: var(--text);
    border-color: var(--control-border);
  }
  .on {
    color: var(--accent-soft-text);
  }
  /* A chip that is filtering looks switched on. */
  .chips :global(.pick.chip:has(.on)),
  .toggle[aria-pressed='true'] {
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .clear {
    padding: 0 var(--space-2);
    border: 0;
    background: none;
    color: var(--accent);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .clear:hover {
    text-decoration: underline;
  }
  .sort {
    flex: none;
    margin-left: auto;
  }
</style>
