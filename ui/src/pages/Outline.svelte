<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // All pages of a project or a personal space: the tree at full width, with a filter.
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import SpaceHead from '../spaces/SpaceHead.svelte';
  import { formatCount } from '../lib/format.js';
  import { tooltip } from '../lib/tooltip.js';
  import { buildPath, pagesHref } from '../lib/pages/paths.js';
  import { findPages } from '../lib/pages/tree.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { newPage } from './actions.svelte.js';
  import PageTree from './PageTree.svelte';

  /** @type {{ home: import('./home.svelte.js').Home, project?: any, meta?: any }} */
  let { home, project = null, meta = null } = $props();
  const mine = $derived(!!home.space && home.isAdmin);
  const store = $derived(home.store);

  const MOST = 200;
  let query = $state('');
  /** @type {HTMLInputElement} */ let filter = $state();
  /** @type {any} */ let tree = $state();
  const found = $derived(query.trim() ? findPages(store.tree, query) : null);
  const count = $derived(store.nodes.length);
  const branches = $derived(store.tree.below.size > 1);
  const allOpen = $derived(branches && [...store.tree.below.keys()].every((id) => id === null || store.expanded.has(id)));

  $effect(() =>
    registerCommands([
      { id: 'pages-filter', title: 'Filter pages', group: 'Pages', keys: 'f', icon: 'filter', keywords: 'find search', run: () => filter?.focus() },
      { id: 'pages-tree', title: 'Walk through the pages', group: 'Pages', keys: 'j', palette: false, run: () => tree?.focusRow() },
      { id: 'pages-expand', title: 'Open all branches', group: 'Pages', icon: 'chevron-down', run: () => store.expandAll() },
      { id: 'pages-collapse', title: 'Close all branches', group: 'Pages', icon: 'chevron-right', run: () => store.collapseAll() },
      ...(home.canEdit
        ? [
            { id: 'tree-rename', title: 'Rename the page', group: 'Page tree', keys: 'f2', palette: false, bind: false, run: () => {} },
            { id: 'tree-move', title: 'Pick up or drop the page', group: 'Page tree', keys: 'space', palette: false, bind: false, run: () => {} },
            { id: 'tree-trash', title: 'Move the page to trash', group: 'Page tree', keys: 'delete', palette: false, bind: false, run: () => {} },
          ]
        : []),
    ]),
  );

  function onFilterKey(e) {
    if (e.key === 'Escape' && query) {
      e.preventDefault();
      e.stopPropagation();
      query = '';
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (found) document.querySelector('.found a')?.focus();
      else tree?.focusRow();
    }
  }
</script>

<header class="head">
  {#if project}<ProjectSwatch {project} size={44} />{/if}
  <div class="grow">
    {#if home.space}<SpaceHead {home} members={meta?.membersKnown ? meta.members : null} />{:else}
      <h1 tabindex="-1">Pages</h1>
      <p class="sub">{home.name}</p>
    {/if}
    {#if writesPaused()}
      <PausedNote />
    {:else if !home.canEdit && !home.space?.access_expires_at}
      <p class="sub note"><Icon name="eye" size={14} />{project?.is_archived ? 'Archived: everything here is read-only.' : home.readOnly || 'You can read these pages but not change them.'}</p>
    {/if}
  </div>
  <div class="actions">
    {#if project && home.isAdmin}<IconButton icon="settings" label="Project settings" variant="secondary" onclick={() => navigate(`/projects/${encodeURIComponent(project.key)}/settings`)} />{/if}
    {#if mine}<IconButton icon="settings" label="Sharing and settings" variant="secondary" onclick={() => navigate(pagesHref(home.base, { view: 'settings' }))} />{/if}
    {#if home.mayWrite}<IconButton icon="trash" label="Trash" variant="secondary" onclick={() => navigate(pagesHref(home.base, { view: 'trash' }))} />{/if}
    {#if home.canEdit && count}<Button variant="primary" icon="plus" onclick={() => newPage(home)} {@attach tooltip('Create page', { shortcut: '⇧C' })}>New page</Button>{/if}
  </div>
</header>

{#if store.status === 'loading' || store.status === 'idle'}
  <div class="panel wait" aria-busy="true" aria-label="Loading pages">
    {#each { length: 7 } as _, i (i)}<div class="sk" style:padding-left="{[0, 20, 20, 40, 0, 20, 0][i]}px"><Skeleton width="{34 + ((i * 19) % 40)}%" /></div>{/each}
  </div>
{:else if store.status === 'error'}
  <div class="panel">
    <EmptyState level={2} icon="alert" title="The pages didn’t load">
      {store.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => store.load({ force: true })}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !count}
  <div class="panel">
    <EmptyState level={2} icon="page" title={home.canEdit ? 'Write your first page' : 'No pages yet'}>
      {mine && home.canEdit ? 'Notes, drafts, a plan that is not ready for others: this is your place for them. When a page is ready, share this project or move the page to another one.' : home.canEdit ? 'Plans, decisions, how things work: pages keep what an issue is too small for. Put pages inside pages to give them a place.' : home.space ? 'Pages show up here as soon as one is written.' : 'Members of this project can write pages here.'}
      {#snippet actions()}{#if home.canEdit}<Button variant="primary" icon="plus" onclick={() => newPage(home)}>New page</Button>{/if}{/snippet}
    </EmptyState>
  </div>
{:else}
  <div class="bar" role="search" aria-label="Filter pages">
    <label class="filter">
      <Icon name="search" size={16} />
      <span class="visually-hidden">Filter pages by title</span>
      <input type="search" placeholder="Filter by title" bind:value={query} bind:this={filter} onkeydown={onFilterKey} />
      {#if !query}<Kbd keys="f" subtle />{/if}
    </label>
    <span class="count" role="status">{found ? `${formatCount(found.length)} of ${formatCount(count)} pages` : `${formatCount(count)} ${count === 1 ? 'page' : 'pages'}`}</span>
    {#if branches && !found}<Button size="sm" variant="ghost" onclick={() => (allOpen ? store.collapseAll() : store.expandAll())}>{allOpen ? 'Close all' : 'Open all'}</Button>{/if}
  </div>
  {#if found}
    {#if found.length}
      <ul class="panel found" role="list" aria-label="Pages found">
        {#each found.slice(0, MOST) as { node, line } (node.id)}
          <li>
            <a href={buildPath(home.base, [...line, node].map((n) => n.slug), node.short_id)}>
              <Icon name="page" size={16} />
              <span class="title" dir="auto">{node.title}</span>
              {#if line.length}<span class="in">in {line.map((n) => n.title).join(' / ')}</span>{/if}
            </a>
          </li>
        {/each}
        {#if found.length > MOST}<li class="rest">{formatCount(found.length - MOST)} more. Add a word to narrow them down.</li>{/if}
      </ul>
    {:else}
      <div class="panel">
        <EmptyState level={2} icon="search" title="No page has these words in its title">
          {#snippet actions()}<Button onclick={() => ((query = ''), filter?.focus())}>Clear the filter</Button>{/snippet}
        </EmptyState>
      </div>
    {/if}
  {:else}
    <div class="panel outline"><PageTree bind:this={tree} {home} label="Pages of {home.name}" outline /></div>
    {#if home.canEdit}
      <p class="hint"><Kbd keys="space" subtle /> picks a page up, arrows move it, <Kbd keys="f2" subtle /> renames it. Or drag it.</p>
    {/if}
  {/if}
{/if}

<style>
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin-bottom: var(--space-5);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .sub {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0;
    color: var(--text-muted);
  }
  .note {
    margin-top: var(--space-1);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .filter {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex: 0 1 300px;
    min-width: 120px;
    height: var(--control-md);
    padding: 0 var(--space-2-5);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text-muted);
  }
  .filter:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .filter input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: none;
    color: var(--text);
    font: inherit;
  }
  .count {
    margin-right: auto;
    color: var(--text-muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .outline {
    padding: var(--space-2);
  }
  .wait {
    display: grid;
    gap: var(--space-5);
    padding: var(--space-5);
  }
  .found {
    margin: 0;
    padding: var(--space-2);
    list-style: none;
  }
  .found a {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 40px;
    padding: 0 var(--space-2-5);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    text-decoration: none;
  }
  .found a:hover {
    background: var(--surface-2);
  }
  .found :global(.icon) {
    flex: none;
  }
  .title,
  .in {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .title {
    color: var(--text);
  }
  .in {
    flex: 1;
    min-width: 40px;
    font-size: var(--text-sm);
  }
  .rest,
  .hint {
    padding: var(--space-2) var(--space-2-5);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  @media (max-width: 560px) {
    .head {
      flex-wrap: wrap;
    }
    .actions {
      flex-direction: row-reverse;
      width: 100%;
    }
    .actions > :global(.btn) {
      flex: 1;
      justify-content: center;
    }
    .actions:not(:has(> :global(.btn))) {
      flex-direction: row;
    }
  }
  @media (hover: none), (max-width: 560px) {
    .hint {
      display: none;
    }
  }
</style>
