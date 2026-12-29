<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Every project one can see: those of teams, one's own personal project, and
  // those of others that are shared with one or open to everyone.
  import { tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Avatar from '../components/Avatar.svelte';
  import Badge from '../components/Badge.svelte';
  import Icon from '../components/Icon.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import CreateProjectDialog from './projects/CreateProjectDialog.svelte';
  import { api } from '../lib/api.js';
  import { filterList } from '../lib/fuzzy.js';
  import { relativeTime } from '../lib/format.js';
  import { withMore } from '../lib/lists.js';
  import { basePath, pagesHref } from '../lib/pages/paths.js';
  import { ROLE_LABEL, visibilityOf } from '../lib/projects.js';
  import CreateSpace from '../spaces/CreateSpace.svelte';
  import { SPACE_ROLE, SPACE_VISIBILITY } from '../spaces/words.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { instance } from '../state/instance.svelte.js';
  import { failToast } from '../state/issues.svelte.js';
  import { correctAddress, nav, navigate } from '../state/nav.svelte.js';
  import { projects, loadProjects } from '../state/projects.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { CREATE_SPACE, isMine, loadSpaces, mySpace, sharedSpaces, spaces, spaceTitle } from '../state/spaces.svelte.js';
  import { saved, toast } from '../state/toasts.svelte.js';
  import { ui } from '../state/ui.svelte.js';

  /** @type {{ query?: Record<string, string> }} */
  let { query = {} } = $props();

  let filter = $state('');
  let showArchived = $state(false);
  let creating = $state(false);
  let creatingMine = $state(false);
  let heading = $state(/** @type {HTMLElement|undefined} */ (undefined));

  // The old address of the list of personal projects.
  $effect(() => {
    if (nav.path === '/u') correctAddress('/projects');
  });

  // Open the create dialog when asked from the palette, a shortcut or Home.
  $effect(() => {
    if (ui.createProjectPending) {
      ui.createProjectPending = false;
      creating = true;
    }
  });

  $effect(() => {
    loadProjects({ force: true });
    loadSpaces();
  });

  // ---- Personal projects ----
  const on = $derived(instance.personal_spaces_enabled !== false);
  const mine = $derived(mySpace());
  const canCreateMine = $derived(on && spaces.status === 'ready' && !mine);

  // From "Create my personal project", wherever that is (CREATE_SPACE).
  $effect(() => {
    if (query.new !== 'personal' || !['ready', 'error'].includes(spaces.status)) return;
    untrack(() => {
      if (canCreateMine) creatingMine = true;
      else if (!on && !mine) toast.info('Personal projects are switched off here. An administrator can switch them on.');
      navigate('/projects', { replace: true });
    });
  });

  // Those that everyone can read: many, perhaps, so the server searches them.
  let open = $state.raw({ q: '', items: /** @type {any[]} */ ([]), next: /** @type {string|null} */ (null), status: 'loading' });
  let asked = 0;
  async function find(q, cursor = null) {
    const turn = ++asked;
    try {
      const page = await api.get(`/spaces?limit=50${q ? `&q=${encodeURIComponent(q)}` : ''}${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      if (turn !== asked) return;
      const items = (page.items ?? page).filter((s) => !s.shared_with_me && !s.access_expires_at);
      open = { q, items: cursor ? withMore(open.items, items) : items, next: page.next_cursor ?? null, status: 'ready' };
    } catch (e) {
      if (turn !== asked) return;
      if (cursor) failToast('The other personal projects didn’t load', e);
      else open = { q, items: [], next: null, status: 'error' };
    }
  }
  $effect(() => {
    if (!on) return void (open = { q: '', items: [], next: null, status: 'ready' });
    void spaces.items; // one more is shared with you, or one less
    const q = filter.trim();
    const timer = setTimeout(() => find(q), q ? 200 : 0);
    return () => clearTimeout(timer);
  });
  function retry() {
    if (spaces.status === 'error') loadSpaces({ force: true });
    if (open.status === 'error') find(filter.trim());
  }

  async function leave(space) {
    const yes = await confirmAction({
      title: `Leave ${spaceTitle(space)}?`,
      body: `It is not shared with you any more${space.visibility === 'internal' ? ', though everyone who is signed on can still read it' : ''}. Only its owner can share it with you again.`,
      confirmLabel: 'Leave',
      danger: true,
    });
    if (!yes) return;
    try {
      await api.delete(`/projects/${space.id}/members/${session.user.id}`);
      await loadSpaces({ force: true });
      saved(spaceTitle(space), { verb: 'is not shared with you any more' });
      // The button that was pressed is gone.
      await tick();
      heading?.focus();
    } catch (e) {
      failToast(`You didn’t leave ${spaceTitle(space)}`, e);
    }
  }

  // ---- All of them, as the rows of one table ----
  const teamRow = (p) => ({
    ...p,
    href: `/projects/${encodeURIComponent(p.key)}`,
    vis: visibilityOf(p.visibility),
    role: ROLE_LABEL[p.my_role] ?? p.my_role,
    words: `${p.name} ${p.key}`,
    more: `${p.description ?? ''} ${p.lead?.display_name ?? ''}`,
  });
  /** Its key is internal, so there is none here. */
  const personalRow = (s) => ({
    id: s.id,
    space: s,
    name: isMine(s) ? spaceTitle(s) : s.name,
    description: isMine(s) && !on ? 'Personal projects are switched off here: you can only read it.' : '',
    lead: s.owner,
    updated_at: s.updated_at,
    my_role: s.my_role,
    href: basePath({ space: s.name }),
    vis: SPACE_VISIBILITY.find((v) => v.id === s.visibility),
    role: SPACE_ROLE[s.my_role],
    words: s.name,
    more: `personal project ${s.owner?.display_name ?? ''} ${s.owner?.username ?? ''}`,
  });

  const archivedCount = $derived(projects.items.filter((p) => p.is_archived).length);
  const visible = $derived.by(() => {
    const theirs = withMore(sharedSpaces(), open.items).filter((s) => s.id !== mine?.id);
    const pool = [
      ...projects.items.filter((p) => showArchived || !p.is_archived).map(teamRow),
      ...[mine, ...theirs].filter(Boolean).map(personalRow),
    ];
    return filterList(filter, pool, (p) => p.words, (p) => p.more);
  });

  const waiting = $derived(projects.status !== 'ready' || ['idle', 'loading'].includes(spaces.status));
  /** Nothing at all, and not only nothing that matches. */
  const none = $derived(!waiting && !projects.items.length && !visible.length && !filter.trim() && !open.next && open.status !== 'loading');

  function onRowClick(e, p) {
    if (e.target.closest('a, button')) return;
    navigate(p.href);
  }
</script>

<div class="page">
  <header class="page-header">
    <div>
      <h1 tabindex="-1" bind:this={heading}>Projects</h1>
      <p>Every project you can see.</p>
    </div>
    <div class="create">
      {#if canCreateMine}<Button href={CREATE_SPACE} icon="plus">Create my personal project</Button>{/if}
      {#if !none}<Button variant="primary" icon="plus" onclick={() => (creating = true)}>Create project</Button>{/if}
    </div>
  </header>

  {#if projects.status === 'error'}
    <div class="panel">
      <EmptyState icon="alert" title="Projects didn't load">
        {projects.error}
        {#snippet actions()}<Button icon="refresh" onclick={() => loadProjects({ force: true })}>Try again</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if none}
    <div class="panel">
      <EmptyState icon="ticket" title="Start your first project">
        A project collects the issues and pages of one team or product. Give it a name and a short key; you can change both later.
        {#snippet actions()}
          <Button variant="primary" icon="plus" onclick={() => (creating = true)}>Create project</Button>
          <Button href="/explorer/createProject" icon="api">Use the API</Button>
        {/snippet}
      </EmptyState>
    </div>
  {:else}
    <div class="toolbar">
      <div class="search">
        <Input leadingIcon="search" bind:value={filter} label="Filter projects" hideLabel placeholder="Filter by name, key or person" type="search" onkeydown={(e) => e.key === 'Escape' && filter && (e.stopPropagation(), (filter = ''))} />
      </div>
      {#if archivedCount}
        <label class="toggle"><input type="checkbox" bind:checked={showArchived} /> Show archived ({archivedCount})</label>
      {/if}
      <span class="count" aria-live="polite">{#if !waiting}{visible.length}{open.next ? '+' : ''} {visible.length === 1 ? 'project' : 'projects'}{/if}</span>
    </div>

    <div class="panel table-wrap">
      <table>
        <thead>
          <tr>
            <th scope="col">Project</th>
            <th scope="col" class="c-key">Key</th>
            <th scope="col" class="c-lead">Lead</th>
            <th scope="col" class="c-vis">Visible to</th>
            <th scope="col" class="c-role">Your role</th>
            <th scope="col" class="c-upd">Updated</th>
          </tr>
        </thead>
        <tbody>
          {#if waiting}
            {#each { length: 4 } as _}
              <tr class="sk">
                <td><div class="name-cell"><Skeleton width="28px" height="28px" radius="8px" /><Skeleton width="50%" height="13px" /></div></td>
                <td class="c-key"><Skeleton width="44px" /></td>
                <td class="c-lead"><Skeleton width="90px" /></td>
                <td class="c-vis"><Skeleton width="70px" /></td>
                <td class="c-role"><Skeleton width="54px" /></td>
                <td class="c-upd"><Skeleton width="60px" /></td>
              </tr>
            {/each}
          {:else}
            {#each visible as p (p.id)}
              <tr onclick={(e) => onRowClick(e, p)} class:archived={p.is_archived}>
                <td>
                  <div class="name-cell">
                    {#if p.space}<Avatar user={p.space.owner} size={28} decorative />{:else}<ProjectSwatch project={p} size={28} />{/if}
                    <div class="name">
                      <a href={p.href}>{p.name}</a>
                      {#if p.description}<span class="desc">{p.description}</span>{/if}
                    </div>
                    {#if p.space}
                      {#if !isMine(p.space)}<Badge>Personal</Badge>{/if}
                      {#if isMine(p.space) && !on}<a class="aside" href={pagesHref({ space: p.space.name }, { view: 'settings' })}>Export…<span class="visually-hidden"> {p.name}</span></a>{/if}
                      {#if p.space.shared_with_me && !isMine(p.space)}<button type="button" class="aside" onclick={() => leave(p.space)}>Leave…<span class="visually-hidden"> {p.name}</span></button>{/if}
                    {/if}
                    {#if p.is_archived}
                      <Badge>Archived</Badge>
                      {#if p.my_role === 'admin'}<a class="aside" href="/projects/{encodeURIComponent(p.key)}/settings#archive">Restore…<span class="visually-hidden"> {p.name}</span></a>{/if}
                    {/if}
                  </div>
                </td>
                <td class="c-key">{#if !p.space}<span class="mono">{p.key}</span>{/if}</td>
                <td class="c-lead">
                  {#if p.lead}<span class="lead"><Avatar user={p.lead} size={22} decorative />{p.lead.display_name || p.lead.username}</span>{:else}<span class="muted">{p.space ? 'Someone who left' : 'No lead'}</span>{/if}
                </td>
                <td class="c-vis"><span class="vis"><Icon name={p.vis.icon} size={14} />{p.vis.short}</span></td>
                <td class="c-role">{#if p.my_role}<Badge tone={p.my_role === 'admin' ? 'accent' : 'neutral'}>{p.role}</Badge>{/if}</td>
                <td class="c-upd muted">{relativeTime(p.updated_at)}</td>
              </tr>
            {:else}
              <tr>
                <td colspan="6">
                  {#if on && open.q !== filter.trim()}<p class="muted" role="status">Searching…</p>{:else}
                  <EmptyState compact icon="search" title="No projects match “{filter}”">
                    Try a key like PLAT, or part of a lead’s or owner’s name.
                    {#snippet actions()}<Button size="sm" onclick={() => (filter = '')}>Clear filter</Button>{/snippet}
                  </EmptyState>
                  {/if}
                </td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
    {#if open.next}<div class="more"><Button variant="ghost" onclick={() => find(open.q, open.next)}>Show more personal projects</Button></div>{/if}
  {/if}
  {#if projects.status !== 'error' && (spaces.status === 'error' || open.status === 'error')}
    <p class="failed" role="alert">Some personal projects didn’t load. <Button size="sm" onclick={retry}>Try again</Button></p>
  {/if}
</div>

<CreateProjectDialog bind:open={creating} />
<CreateSpace bind:open={creatingMine} />

<style>
  h1:focus {
    outline: none;
  }
  .create {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .more,
  .failed {
    margin: var(--space-3) 0 0;
    text-align: center;
  }
  .failed {
    color: var(--text-muted);
  }
  .toolbar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin-bottom: var(--space-3);
  }
  .search {
    position: relative;
    width: min(340px, 100%);
  }
  .toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .toggle input {
    accent-color: var(--accent-solid);
  }
  .count {
    margin-left: auto;
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  .table-wrap {
    overflow: hidden;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th {
    padding: var(--space-2-5) var(--space-4);
    text-align: left;
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
    white-space: nowrap;
  }
  td {
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--border);
    vertical-align: middle;
  }
  tbody tr:last-child td {
    border-bottom: 0;
  }
  tbody tr:not(.sk) {
    cursor: pointer;
    transition: background-color var(--dur-1) var(--ease-out);
  }
  tbody tr:not(.sk):hover {
    background: var(--surface-2);
  }
  tbody tr:has(a:focus-visible) {
    background: var(--surface-2);
  }
  .aside {
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  button.aside {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font-family: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  .archived {
    opacity: 0.7;
  }
  .name-cell {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
  }
  .name {
    display: grid;
    min-width: 0;
  }
  .name a {
    color: var(--text);
    font-weight: var(--weight-semibold);
    text-decoration: none;
  }
  .name a:hover {
    color: var(--accent);
  }
  .desc {
    font-size: var(--text-sm);
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 44ch;
  }
  .c-key .mono {
    color: var(--text-muted);
  }
  .lead,
  .vis {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    white-space: nowrap;
  }
  .vis {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .c-upd {
    white-space: nowrap;
    font-size: var(--text-sm);
  }
  @media (max-width: 1100px) {
    .c-upd,
    .c-vis {
      display: none;
    }
  }
  @media (max-width: 760px) {
    .c-lead,
    .c-role {
      display: none;
    }
    .toolbar {
      flex-wrap: wrap;
    }
  }
</style>
