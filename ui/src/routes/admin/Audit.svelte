<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The audit log as a timeline: filters in the URL, keyset paging as you
  // scroll, a human summary per entry with the raw record one click away, and
  // exports with exactly the same filters.
  import { tick } from 'svelte';
  import Button from '../../components/Button.svelte';
  import Input from '../../components/Input.svelte';
  import Select from '../../components/Select.svelte';
  import Avatar from '../../components/Avatar.svelte';
  import Icon from '../../components/Icon.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import { api } from '../../lib/api.js';
  import { formatDateTime } from '../../lib/format.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { filtersHref, isFiltered, parseFilters, apiParams } from './lib/filters.js';
  import { fetchPage } from './lib/adminApi.js';
  import { createPager, infinite } from './lib/pager.svelte.js';
  import { actionOptions, actorName, AUDIT_FILTERS, exportHref, targetLabel, targetTitle } from './lib/audit.js';
  import { groupByDay } from './lib/text.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const PATH = '/admin/audit';
  const filters = $derived(parseFilters(query, AUDIT_FILTERS));
  const filtered = $derived(isFiltered(filters, AUDIT_FILTERS));
  const setFilter = (patch) => navigate(filtersHref(PATH, { ...filters, ...patch }, AUDIT_FILTERS), { replace: true });
  // Filtering from an entry replaces the list (and the clicked chip with it):
  // keep keyboard focus on the filter field that now holds the value.
  let filterBar = $state(null);
  async function filterFrom(patch, field) {
    setFilter(patch);
    await tick();
    filterBar?.querySelector(`[data-filter="${field}"] :is(input, select)`)?.focus();
  }
  const clearAll = () => ((actor = ''), (targetId = ''), navigate(PATH, { replace: true }));

  let facets = $state({ actions: [], target_types: [] });
  $effect(() => {
    api.get('/admin/audit/facets').then((f) => (facets = f)).catch(() => {});
  });

  // Scrolling stops at MAX entries: past that, narrowing or exporting serves better.
  const MAX = 1000;
  const pager = createPager((cursor, signal) => fetchPage('/admin/audit', apiParams(filters, AUDIT_FILTERS), { cursor, signal, limit: 100 }), { max: MAX });
  const key = $derived(JSON.stringify(filters));
  $effect(() => {
    key;
    expanded = new Set();
    pager.reset();
    return () => pager.abort();
  });
  const groups = $derived(groupByDay(pager.state.items));

  // Text filters commit on Enter or blur, so typing doesn't refetch per key.
  // They follow the URL too (back/forward, links from other screens).
  let actor = $state('');
  let targetId = $state('');
  $effect(() => {
    actor = filters.actor;
    targetId = filters.target_id;
  });
  const commitText = () => (actor.trim() !== filters.actor || targetId.trim() !== filters.target_id) && setFilter({ actor: actor.trim(), target_id: targetId.trim() });
  const onEnter = (e) => e.key === 'Enter' && (e.preventDefault(), commitText());

  let expanded = $state(new Set());
  function toggle(id) {
    const next = new Set(expanded);
    next.has(id) ? next.delete(id) : next.add(id);
    expanded = next;
  }

  // ---- export (?export=1 from the palette opens it)
  let exportOpen = $state(false);
  $effect(() => {
    if (query.export) {
      exportOpen = true;
      navigate(filtersHref(PATH, filters, AUDIT_FILTERS), { replace: true });
    }
  });

  const time = (iso) => new Date(iso).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  // The local calendar date (date inputs and the filters are local days, not UTC).
  const now = new Date();
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
</script>

<div class="adm-head">
  <div>
    <h2>Audit log</h2>
    <p>Who did what, and when: sign-ons, account changes, settings and every privileged action. Newest first.</p>
  </div>
  <div class="adm-actions">
    <Button icon="download" onclick={() => (exportOpen = true)}>Export</Button>
  </div>
</div>

<div class="adm-filters" role="search" aria-label="Filter the audit log" bind:this={filterBar}>
  <div class="grow" data-filter="actor">
    <Input label="Who" bind:value={actor} placeholder="Username or user ID" leadingIcon="user" onkeydown={onEnter} onblur={commitText} spellcheck="false" autocapitalize="none" />
  </div>
  <div class="mid" data-filter="action">
    <Select label="Action" value={filters.action} onchange={(e) => setFilter({ action: e.currentTarget.value })} options={actionOptions(facets.actions, filters.action)} />
  </div>
  <div class="narrow">
    <Select
      label="Target"
      value={filters.target_type}
      onchange={(e) => setFilter({ target_type: e.currentTarget.value })}
      options={[{ value: '', label: 'Anything' }, ...facets.target_types.map((t) => ({ value: t.value, label: `${t.value} (${t.count})` })), ...(filters.target_type && !facets.target_types.some((t) => t.value === filters.target_type) ? [{ value: filters.target_type, label: filters.target_type }] : [])]}
    />
  </div>
  <div class="narrow" data-filter="target">
    <Input label="Target ID" bind:value={targetId} placeholder="Exact ID" onkeydown={onEnter} onblur={commitText} spellcheck="false" class="mono-input" />
  </div>
  <div class="date">
    <Input label="From" type="date" value={filters.from} max={filters.to || today} onchange={(e) => setFilter({ from: e.currentTarget.value })} />
  </div>
  <div class="date">
    <Input label="To" type="date" value={filters.to} min={filters.from || undefined} max={today} onchange={(e) => setFilter({ to: e.currentTarget.value })} hint={filters.to ? 'Including that day' : undefined} />
  </div>
  {#if filtered}<Button variant="ghost" icon="x" onclick={clearAll}>Clear</Button>{/if}
</div>

{#if pager.state.status === 'loading'}
  <div class="timeline" aria-busy="true" aria-label="Loading the audit log">
    {#each { length: 6 } as _}<div class="sk"><Skeleton width="48px" /><Skeleton circle height="24px" /><Skeleton width="55%" /></div>{/each}
  </div>
{:else if pager.state.status === 'error' && !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="alert" title="The audit log didn't load">
      {pager.state.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => pager.reset()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="history" title={filtered ? 'Nothing matches these filters' : 'Nothing recorded yet'}>
      {filtered ? 'Widen the dates or clear a filter.' : 'Sign-ons and changes will appear here as they happen.'}
      {#snippet actions()}{#if filtered}<Button onclick={clearAll}>Clear filters</Button>{/if}{/snippet}
    </EmptyState>
  </div>
{:else}
  <div class="timeline">
    {#each groups as g (g.label)}
      <section aria-label={g.label}>
        <h3 class="day">{g.label}</h3>
        <ol class="entries" role="list">
          {#each g.items as e (e.id)}
            {@const open = expanded.has(e.id)}
            <li class="entry" class:open>
              <time datetime={e.at} title={formatDateTime(e.at)}>{time(e.at)}</time>
              <span class="who">
                {#if e.actor}<button type="button" class="who-btn" onclick={() => ((actor = e.actor.username), filterFrom({ actor: e.actor.username }, 'actor'))} aria-label="Show everything {actorName(e)} did" title="Show everything {actorName(e)} did"><Avatar user={e.actor} size={24} decorative /></button>{:else}<span class="anon" aria-hidden="true"><Icon name="user" size={14} /></span>{/if}
              </span>
              <div class="what">
                <p class="summary">{e.summary}</p>
                <div class="meta">
                  <button type="button" class="chip mono" onclick={() => filterFrom({ action: e.action }, 'action')} title="Show only {e.action}">{e.action}</button>
                  <button type="button" class="chip" onclick={() => ((targetId = e.target_id), filterFrom({ target_type: e.target_type, target_id: e.target_id }, 'target'))} title={targetTitle(e)}>{targetLabel(e)}</button>
                  {#if e.data?.ip}<span class="ip mono">{e.data.ip}</span>{/if}
                </div>
                {#if open}
                  <div class="raw">
                    <pre class="adm-json" aria-label="Raw audit entry">{JSON.stringify(e, null, 2)}</pre>
                  </div>
                {/if}
              </div>
              <button type="button" class="expand" aria-expanded={open} aria-label="{open ? 'Hide' : 'Show'} raw details for: {e.summary}" onclick={() => toggle(e.id)}>
                <Icon name="braces" size={15} />
              </button>
            </li>
          {/each}
        </ol>
      </section>
    {/each}
    {#if pager.state.capped}
      <div class="adm-note info capped" role="status">
        <Icon name="info" size={16} />
        <span>Showing the newest {MAX.toLocaleString()} entries{filtered ? ' that match' : ''}. Narrow the filters to look further back, or export to get every entry.</span>
        <Button size="sm" icon="download" onclick={() => (exportOpen = true)}>Export</Button>
      </div>
    {:else if pager.state.cursor}
      <div class="adm-more" {@attach infinite(() => pager.more())}>
        <Button loading={pager.state.status === 'more'} onclick={() => pager.more()}>Load older entries</Button>
      </div>
    {:else}
      <p class="end muted">That's everything{filtered ? ' matching these filters' : ''}.</p>
    {/if}
  </div>
{/if}

<Dialog bind:open={exportOpen} title="Export the audit log" description="Downloads every entry matching the current filters, not just what's loaded.">
  <ul class="exports" role="list">
    <li>
      <div><strong>CSV</strong><p class="muted">Opens in spreadsheets. One row per entry, details as JSON.</p></div>
      <Button href={exportHref(filters, 'csv')} icon="download" download="oxidocket-audit.csv" data-native onclick={() => (exportOpen = false)}>Download CSV</Button>
    </li>
    <li>
      <div><strong>NDJSON</strong><p class="muted">One JSON object per line, for log tools and scripts.</p></div>
      <Button href={exportHref(filters, 'ndjson')} icon="download" download="oxidocket-audit.ndjson" data-native onclick={() => (exportOpen = false)}>Download NDJSON</Button>
    </li>
  </ul>
  <p class="muted filters-note">{filtered ? 'Filters apply: who, action, target and dates as set above.' : 'No filters: the whole log.'}</p>
  {#snippet footer()}<Button variant="ghost" onclick={() => (exportOpen = false)}>Close</Button>{/snippet}
</Dialog>

<style>
  .mid {
    flex: 0 1 220px;
  }
  .date {
    flex: 0 1 160px;
  }
  .adm-filters :global(.mono-input input) {
    font-family: var(--font-mono);
  }
  .timeline {
    display: grid;
    gap: var(--space-5);
  }
  .sk {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2) 0;
  }
  .day {
    position: sticky;
    top: var(--topbar-height);
    z-index: 2;
    padding: var(--space-2) 0;
    font-family: var(--font-sans);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
    letter-spacing: 0;
    background: var(--bg);
  }
  .entries {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .entry {
    display: grid;
    grid-template-columns: 72px 28px minmax(0, 1fr) auto;
    gap: var(--space-3);
    align-items: start;
    padding: var(--space-3) var(--space-3) var(--space-3) var(--space-4);
  }
  .entry + .entry {
    border-top: 1px solid var(--border);
  }
  .entry.open {
    background: var(--surface-2);
  }
  time {
    padding-top: 3px;
    font-size: var(--text-sm);
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .who {
    padding-top: 1px;
  }
  .who-btn {
    display: block;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: none;
    cursor: pointer;
  }
  .who-btn:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .anon {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 50%;
    background: var(--surface-3);
    color: var(--text-muted);
  }
  .summary {
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
    padding-top: 2px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    margin-top: var(--space-1-5);
  }
  .chip {
    padding: 1px var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-full);
    background: var(--surface-2);
    color: var(--text-muted);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .chip:hover {
    color: var(--text);
    border-color: var(--border-strong);
  }
  .ip {
    font-size: var(--text-xs);
    color: var(--text-faint);
    align-self: center;
  }
  .raw {
    margin-top: var(--space-3);
  }
  .expand {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .expand:hover,
  .expand[aria-expanded='true'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .capped {
    align-items: center;
  }
  .capped span {
    flex: 1;
  }
  .end {
    text-align: center;
    font-size: var(--text-sm);
  }
  .exports {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .exports li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-3);
  }
  .exports li + li {
    border-top: 1px solid var(--border);
  }
  .exports p {
    font-size: var(--text-sm);
  }
  .filters-note {
    margin-top: var(--space-3);
    font-size: var(--text-sm);
  }
  @media (max-width: 640px) {
    .entry {
      grid-template-columns: 28px minmax(0, 1fr) auto;
    }
    time {
      grid-column: 2;
      grid-row: 2;
      padding: 0;
    }
  }
</style>
