<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Saved filters: starred, yours, and shared with you. Opening one loads it
  // into search and runs it.
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Menu from '../components/Menu.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import Tabs from '../components/Tabs.svelte';
  import SaveFilterDialog from '../search/SaveFilterDialog.svelte';
  import Prose from '../search/Prose.svelte';
  import { deleteFilter, filterHref, setStar, sharedWith } from '../search/filters.js';
  import { api } from '../lib/api.js';
  import { relativeTime } from '../lib/format.js';
  import { tooltip } from '../lib/tooltip.js';
  import { nav, navigate, page } from '../state/nav.svelte.js';
  import { withMore } from '../lib/lists.js';
  import { searchHref } from '../lib/oql/url.js';

  /** @type {{ params: { tab?: string } }} */
  let { params } = $props();

  const TABS = [
    { id: 'starred', label: 'Starred' },
    { id: 'mine', label: 'Mine' },
    { id: 'shared', label: 'Shared with me' },
  ];
  // The URL is the tab: switching pushes history, so Back returns to the last tab.
  const tab = $derived(TABS.some((t) => t.id === params.tab) ? params.tab : 'starred');
  const setTab = (t) => t !== tab && navigate(`/filters/${t}`, { scroll: false });

  let items = $state.raw([]);
  let next = $state(null);
  let status = $state('loading');
  let error = $state('');
  let query = $state('');
  let dialog = $state({ open: false, filter: null });

  async function load({ more = false } = {}) {
    if (!more) status = 'loading';
    const params = new URLSearchParams({ scope: tab, limit: '50' });
    if (query.trim()) params.set('q', query.trim());
    if (more && next) params.set('cursor', next);
    try {
      const res = await api.get(`/filters?${params}`);
      items = more ? withMore(items, res.items) : res.items;
      next = res.next_cursor ?? null;
      status = 'ready';
    } catch (e) {
      error = e.message;
      status = 'error';
    }
  }
  let timer;
  $effect(() => {
    tab;
    query;
    clearTimeout(timer);
    timer = setTimeout(load, query ? 200 : 0);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    page.title = 'Filters';
  });

  const replace = (f) => (items = items.map((x) => (x.id === f.id ? f : x)));
  async function star(f) {
    const updated = await setStar(f, !f.starred);
    if (!updated) return;
    if (tab === 'starred' && !updated.starred) items = items.filter((x) => x.id !== f.id);
    else replace(updated);
  }
  async function remove(f) {
    if (await deleteFilter(f)) items = items.filter((x) => x.id !== f.id);
  }
  const runsText = (f) => (f.run_count === 0 ? 'Never run' : `${f.run_count} ${f.run_count === 1 ? 'run' : 'runs'}`);
  const VIS_ICON = { private: 'lock', project: 'projects', public: 'globe' };
</script>

<div class="page">
  <header class="page-header">
    <div>
      <h1>Filters</h1>
      <p>Saved searches. Star the ones you use, and share them with a project or everyone.</p>
    </div>
    <Button variant="primary" icon="search" href={searchHref({})}>New search</Button>
  </header>

  <Tabs tabs={TABS} bind:value={() => tab, setTab} label="Filters">
    {#snippet panel()}
      <div class="toolbar">
        <label class="find">
          <Icon name="search" size={15} />
          <span class="visually-hidden">Find a filter</span>
          <input type="search" bind:value={query} placeholder="Find by name or description" />
        </label>
      </div>

      {#if status === 'loading'}
        <div class="list" aria-busy="true">
          {#each { length: 5 } as _, i (i)}<div class="row sk"><Skeleton width="40%" /><Skeleton width="20%" /></div>{/each}
        </div>
      {:else if status === 'error'}
        <EmptyState icon="alert" title="Filters didn’t load">{error}{#snippet actions()}<Button icon="refresh" onclick={() => load()}>Try again</Button>{/snippet}</EmptyState>
      {:else if !items.length}
        {#if query}
          <EmptyState icon="search" title="No filters match “{query}”">Try another word.</EmptyState>
        {:else if tab === 'starred'}
          <EmptyState icon="star" title="Nothing starred yet">Star a filter to keep it here and in the command palette.{#snippet actions()}<Button onclick={() => setTab('shared')}>See shared filters</Button>{/snippet}</EmptyState>
        {:else if tab === 'mine'}
          <EmptyState icon="filter" title="You have no filters">Run a search, then choose “Save as filter”.{#snippet actions()}<Button variant="primary" href={searchHref({})}>Start a search</Button>{/snippet}</EmptyState>
        {:else}
          <EmptyState icon="users" title="Nothing shared with you">Filters people share with your projects, or with everyone, appear here.</EmptyState>
        {/if}
      {:else}
        <ul class="list" role="list">
          {#each items as f (f.id)}
            {@const warned = f.validation.valid && f.validation.warnings?.length > 0}
            <li class="row" class:invalid={!f.validation.valid}>
              <button type="button" class="star" class:on={f.starred} aria-pressed={f.starred} aria-label={f.starred ? `Unstar ${f.name}` : `Star ${f.name}`} onclick={() => star(f)}>
                <Icon name={f.starred ? 'star-filled' : 'star'} size={18} />
              </button>
              <div class="main">
                <a class="name" href={filterHref(f)}>{f.name}</a>
                {#if f.description}<p class="desc">{f.description}</p>{/if}
                <code class="oql">{f.oql}</code>
                {#if !f.validation.valid}
                  <p class="why"><Icon name="alert" size={14} /><span>Doesn’t run. <Prose text={f.validation.error?.message} capital />{#if f.validation.error?.hint}. <Prose text={f.validation.error.hint} capital />{/if}</span></p>
                {:else}
                  {#each f.validation.warnings ?? [] as w, wi (wi)}
                    <p class="why caution"><Icon name="info" size={14} /><span><Prose text={w.message} capital />{#if w.hint}. <Prose text={w.hint} capital />{/if}</span></p>
                  {/each}
                {/if}
              </div>
              <div class="facts">
                <span {@attach tooltip(f.visibility === 'private' ? 'Only the owner can use it' : 'Shared: the query, never the issues')}><Icon name={VIS_ICON[f.visibility]} size={14} />{sharedWith(f)}</span>
                {#if !f.is_owner && f.owner}<span>by {f.owner.display_name || f.owner.username}</span>{/if}
                <span {@attach tooltip(f.last_run_at ? `Last run ${relativeTime(f.last_run_at)}` : '')}>{runsText(f)}</span>
                <span>{f.stars} {f.stars === 1 ? 'star' : 'stars'}</span>
                <span class="check" class:bad={!f.validation.valid} class:caution={warned} {@attach tooltip(`Checked ${relativeTime(f.validation.validated_at)}`)}>
                  <Icon name={f.validation.valid && !warned ? 'check-circle' : 'alert'} size={14} />{!f.validation.valid ? 'Invalid' : warned ? 'Check names' : 'Valid'}
                </span>
              </div>
              <Menu
                label="Actions for {f.name}"
                items={[
                  { label: 'Open in search', icon: 'search', onSelect: () => navigate(filterHref(f)) },
                  ...(f.is_owner ? [{ label: 'Rename or share', icon: 'pencil', onSelect: () => (dialog = { open: true, filter: f }) }] : []),
                  ...(f.can_delete ? [{ separator: true }, { label: f.is_owner ? 'Delete' : 'Delete for everyone', icon: 'trash', danger: true, onSelect: () => remove(f) }] : []),
                ]}
              >
                {#snippet trigger()}<Icon name="more" size={18} />{/snippet}
              </Menu>
            </li>
          {/each}
        </ul>
        {#if next}<div class="more"><Button variant="ghost" size="sm" onclick={() => load({ more: true })}>Show more filters</Button></div>{/if}
      {/if}
    {/snippet}
  </Tabs>
</div>

<SaveFilterDialog bind:open={dialog.open} filter={dialog.filter} onsaved={replace} />

<style>
  .toolbar {
    display: flex;
    margin: var(--space-4) 0 var(--space-3);
  }
  .find {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    width: min(360px, 100%);
    padding: 0 var(--space-3);
    min-height: var(--control-md);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text-muted);
  }
  .find:focus-within {
    border-color: var(--accent);
  }
  .find input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: none;
    color: var(--text);
    height: 32px;
  }
  .find input:focus-visible {
    outline: none;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .row {
    display: grid;
    grid-template-columns: auto 1fr auto auto;
    align-items: start;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
  }
  .row + .row {
    border-top: 1px solid var(--border);
  }
  .row.sk {
    grid-template-columns: 1fr auto;
    padding: var(--space-4);
  }
  .star {
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-faint);
    cursor: pointer;
  }
  .star:hover {
    color: var(--warn);
    background: var(--surface-2);
  }
  .star.on {
    color: var(--warn);
  }
  .main {
    min-width: 0;
    display: grid;
    gap: 2px;
    padding-top: 4px;
  }
  .name {
    font-weight: var(--weight-semibold);
    color: var(--text);
    text-decoration: none;
  }
  .name:hover {
    color: var(--accent);
    text-decoration: underline;
  }
  .desc {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .oql {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .why {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-1) var(--space-3);
    max-width: 380px;
    padding-top: 6px;
    font-size: var(--text-xs);
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .facts span {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    white-space: nowrap;
  }
  .check {
    color: var(--accent);
  }
  .check.bad {
    color: var(--danger);
  }
  .check.caution,
  .why.caution {
    color: var(--warn);
  }
  .why.caution > span {
    color: var(--text-muted);
  }
  .more {
    display: flex;
    justify-content: center;
    padding: var(--space-3);
  }
  @media (max-width: 720px) {
    .row {
      grid-template-columns: auto 1fr auto;
    }
    .facts {
      grid-column: 2 / -1;
      justify-content: flex-start;
      padding-top: 0;
    }
  }
</style>
