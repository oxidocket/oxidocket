<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The board's toolbar: quick filters (in the URL, so a filtered board can
  // be shared), the selection, and card density.
  import { untrack } from 'svelte';
  import Avatar from '../components/Avatar.svelte';
  import Icon from '../components/Icon.svelte';
  import Menu from '../components/Menu.svelte';
  import { activeQuickFilters, quickToQuery } from '../lib/board/quickFilters.js';
  import { toSearch } from '../lib/issueFilters.js';
  import { tooltip } from '../lib/tooltip.js';
  import { PRIORITIES } from '../state/issues.svelte.js';
  import { nav, navigate } from '../state/nav.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { density } from './density.svelte.js';

  /** @type {{ model: any, quick: any, selection: Set<string>, onclearselection: () => void, showDensity?: boolean }} */
  let { model, quick, selection, onclearselection, showDensity = true } = $props();

  function set(patch) {
    navigate(`${nav.path}${toSearch(quickToQuery({ ...quick, ...patch }, nav.query))}`, { replace: true, scroll: false });
  }
  const toggle = (key, value) => set({ [key]: quick[key].includes(value) ? quick[key].filter((v) => v !== value) : [...quick[key], value] });

  // The search box types ahead of the URL (debounced); it follows the URL when that changes elsewhere.
  // svelte-ignore state_referenced_locally
  let text = $state(quick.text);
  $effect(() => {
    const t = quick.text;
    if (untrack(() => text.trim()) !== t && document.activeElement?.getAttribute('type') !== 'search') text = t;
  });
  let timer = 0;
  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(() => set({ text: text.trim() }), 200);
  }
  $effect(() => () => clearTimeout(timer));

  // People with cards on the board, most cards first (the avatar row).
  const people = $derived.by(() => {
    const n = new Map();
    for (const cell of model.cells.values()) for (const c of cell.cards) if (c.assignee_id) n.set(c.assignee_id, (n.get(c.assignee_id) ?? 0) + 1);
    return [...n.entries()]
      .sort((a, b) => b[1] - a[1])
      .map(([id]) => model.lookups.users?.[id] ?? { id, display_name: 'Someone' })
      .filter((u) => u.id !== session.user?.id);
  });
  const labels = $derived([...new Set([...model.cells.values()].flatMap((c) => c.cards.flatMap((x) => x.labels)))].sort());
  const types = $derived(Object.entries(model.lookups.types ?? {}).sort((a, b) => (a[1].position ?? 0) - (b[1].position ?? 0)));
  const active = $derived(activeQuickFilters(quick));
  const shownPeople = 6;

  const typeItems = $derived(types.map(([id, t]) => ({ label: t.name, checked: quick.type.includes(id), onSelect: () => toggle('type', id) })));
  const prioItems = $derived(PRIORITIES.map((p) => ({ label: p.label, icon: p.icon, checked: quick.prio.includes(p.id), onSelect: () => toggle('prio', p.id) })));
  const labelItems = $derived(labels.length ? labels.map((l) => ({ label: l, icon: 'tag', checked: quick.label.includes(l), onSelect: () => toggle('label', l) })) : [{ heading: 'No labels on these cards' }]);
  const moreItems = $derived(people.slice(shownPeople).map((u) => ({ label: u.display_name || u.username, checked: quick.who.includes(u.id), onSelect: () => toggle('who', u.id) })));
</script>

<div class="bar" role="toolbar" aria-label="Board filters">
  <label class="search">
    <Icon name="search" size={14} />
    <span class="visually-hidden">Filter cards</span>
    <input type="search" placeholder="Filter cards…" bind:value={text} oninput={onInput} />
  </label>

  <div class="people" role="group" aria-label="Filter by assignee">
    {#if session.user}
      <button type="button" class="person" aria-pressed={quick.who.includes('me')} onclick={() => toggle('who', 'me')} {@attach tooltip('Only my issues')}>
        <Avatar user={session.user} size={26} decorative /><span class="visually-hidden">Only my issues</span>
      </button>
    {/if}
    {#each people.slice(0, shownPeople) as u (u.id)}
      <button type="button" class="person" aria-pressed={quick.who.includes(u.id)} onclick={() => toggle('who', u.id)} {@attach tooltip(u.display_name || u.username)}>
        <Avatar user={u} size={26} decorative /><span class="visually-hidden">{u.display_name || u.username}</span>
      </button>
    {/each}
    {#if moreItems.length}
      <Menu items={moreItems} label="More people" placement="bottom-start" triggerClass="chip-btn">
        {#snippet trigger()}+{moreItems.length}{/snippet}
      </Menu>
    {/if}
  </div>

  <button type="button" class="chip-btn" aria-pressed={quick.who.includes('none')} onclick={() => toggle('who', 'none')}>Unassigned</button>
  <Menu items={typeItems} label="Filter by type" placement="bottom-start" triggerClass="chip-btn {quick.type.length ? 'on' : ''}">
    {#snippet trigger()}Type{quick.type.length ? ` · ${quick.type.length}` : ''}<Icon name="chevron-down" size={12} />{/snippet}
  </Menu>
  <Menu items={prioItems} label="Filter by priority" placement="bottom-start" triggerClass="chip-btn {quick.prio.length ? 'on' : ''}">
    {#snippet trigger()}Priority{quick.prio.length ? ` · ${quick.prio.length}` : ''}<Icon name="chevron-down" size={12} />{/snippet}
  </Menu>
  <Menu items={labelItems} label="Filter by label" placement="bottom-start" triggerClass="chip-btn {quick.label.length ? 'on' : ''}">
    {#snippet trigger()}Label{quick.label.length ? ` · ${quick.label.length}` : ''}<Icon name="chevron-down" size={12} />{/snippet}
  </Menu>
  {#if active}
    <button type="button" class="clear" onclick={() => ((text = ''), set({ text: '', who: [], type: [], prio: [], label: [] }))}>Clear filters</button>
  {/if}

  <span class="grow"></span>

  {#if selection.size}
    <span class="selected">
      {selection.size} selected
      <button type="button" class="x" aria-label="Clear selection" onclick={onclearselection}><Icon name="x" size={12} /></button>
    </span>
  {/if}
  {#if showDensity}
  <div class="density" role="radiogroup" aria-label="Card density">
    <button type="button" role="radio" aria-checked={density.value === 'comfortable'} onclick={() => density.set('comfortable')} {@attach tooltip('Comfortable cards')}>
      <Icon name="board" size={15} /><span class="visually-hidden">Comfortable</span>
    </button>
    <button type="button" role="radio" aria-checked={density.value === 'compact'} onclick={() => density.set('compact')} {@attach tooltip('Compact cards')}>
      <Icon name="layers" size={15} /><span class="visually-hidden">Compact</span>
    </button>
  </div>
  {/if}
</div>

<style>
  .bar {
    /* The containing block of its visually hidden labels: on phones the bar
       scrolls, and labels positioned against the page widened it. */
    position: relative;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    height: var(--control-sm);
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface);
    color: var(--text-muted);
  }
  .search:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--focus);
  }
  .search input {
    width: 160px;
    border: 0;
    outline: none;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
  }
  .people {
    display: flex;
    align-items: center;
  }
  .person {
    margin-left: -4px;
    padding: 0;
    border: 2px solid var(--bg);
    border-radius: 50%;
    background: none;
    cursor: pointer;
    transition: translate var(--dur-1) var(--ease-out);
  }
  .person:first-child {
    margin-left: 0;
  }
  .person:hover {
    translate: 0 -2px;
  }
  .person[aria-pressed='true'] {
    border-color: var(--accent);
    z-index: 1;
  }
  .person:focus-visible {
    outline: 2px solid var(--accent);
  }
  .bar :global(.chip-btn) {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    height: var(--control-sm);
    padding: 0 var(--space-2-5);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-full);
    background: var(--surface);
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .bar :global(.chip-btn:hover) {
    color: var(--text);
    border-color: var(--border-strong);
  }
  .bar :global(.chip-btn[aria-pressed='true']),
  .bar :global(.chip-btn.on) {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .clear {
    border: 0;
    background: none;
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-sm);
    text-decoration: underline;
    cursor: pointer;
  }
  .grow {
    flex: 1;
  }
  .selected {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    padding: 2px 4px 2px 10px;
    border-radius: var(--radius-full);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-size: var(--text-sm);
  }
  .x {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border: 0;
    border-radius: 50%;
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .density {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  .density button {
    display: grid;
    place-items: center;
    width: 26px;
    height: 22px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .density button[aria-checked='true'] {
    background: var(--surface-3);
    color: var(--text);
  }
  /* Phones: one row that scrolls sideways, instead of three wrapped rows. */
  @media (max-width: 720px) {
    .bar {
      flex-wrap: nowrap;
      overflow-x: auto;
      scrollbar-width: none;
      padding-bottom: 2px;
    }
    .bar > :global(*) {
      flex-shrink: 0;
    }
    .grow {
      display: none;
    }
    .search input {
      width: 110px;
    }
  }
</style>
