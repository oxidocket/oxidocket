<script>
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Avatar from '../components/Avatar.svelte';
  import Badge from '../components/Badge.svelte';
  import Icon from '../components/Icon.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import CreateProjectDialog from './projects/CreateProjectDialog.svelte';
  import { filterList } from '../lib/fuzzy.js';
  import { relativeTime } from '../lib/format.js';
  import { projects, loadProjects } from '../state/projects.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { ui } from '../state/ui.svelte.js';

  let filter = $state('');
  let showArchived = $state(false);
  let creating = $state(false);

  const VISIBILITY = { private: { label: 'Members', icon: 'lock' }, internal: { label: 'Signed-in users', icon: 'user' }, public: { label: 'Public', icon: 'globe' } };
  const ROLE = { admin: 'Admin', member: 'Member', viewer: 'Viewer' };

  // Open the create dialog when asked from the palette, a shortcut or Home.
  $effect(() => {
    if (ui.createProjectPending) {
      ui.createProjectPending = false;
      creating = true;
    }
  });

  $effect(() => {
    loadProjects({ force: true });
  });

  const archivedCount = $derived(projects.items.filter((p) => p.is_archived).length);
  const visible = $derived.by(() => {
    const pool = projects.items.filter((p) => showArchived || !p.is_archived);
    if (!filter.trim()) return pool;
    return filterList(filter, pool, (p) => `${p.name} ${p.key}`, (p) => `${p.description ?? ''} ${p.lead?.display_name ?? ''}`);
  });

  function onRowClick(e, p) {
    if (e.target.closest('a, button')) return;
    navigate(`/projects/${encodeURIComponent(p.key)}`);
  }
</script>

<div class="page">
  <header class="page-header">
    <div>
      <h1>Projects</h1>
      <p>Every project you can see. Open one to work on its issues.</p>
    </div>
    {#if projects.status !== 'ready' || projects.items.length}
      <Button variant="primary" icon="plus" onclick={() => (creating = true)}>Create project</Button>
    {/if}
  </header>

  {#if projects.status === 'error'}
    <div class="panel">
      <EmptyState icon="alert" title="Projects didn't load">
        {projects.error}
        {#snippet actions()}<Button icon="refresh" onclick={() => loadProjects({ force: true })}>Try again</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if projects.status === 'ready' && !projects.items.length}
    <div class="panel">
      <EmptyState icon="ticket" title="Start your first project">
        A project collects the issues, boards and sprints for one team or product. Give it a name and a short key; you can change both later.
        {#snippet actions()}
          <Button variant="primary" icon="plus" onclick={() => (creating = true)}>Create project</Button>
          <Button href="/explorer/createProject" icon="api">Use the API</Button>
        {/snippet}
      </EmptyState>
    </div>
  {:else}
    <div class="toolbar">
      <div class="search">
        <Icon name="search" size={16} />
        <Input bind:value={filter} label="Filter projects" hideLabel placeholder="Filter by name, key or lead" type="search" onkeydown={(e) => e.key === 'Escape' && filter && (e.stopPropagation(), (filter = ''))} />
      </div>
      {#if archivedCount}
        <label class="toggle"><input type="checkbox" bind:checked={showArchived} /> Show archived ({archivedCount})</label>
      {/if}
      <span class="count" aria-live="polite">{#if projects.status === 'ready'}{visible.length} {visible.length === 1 ? 'project' : 'projects'}{/if}</span>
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
          {#if projects.status !== 'ready'}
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
              {@const vis = VISIBILITY[p.visibility] ?? VISIBILITY.private}
              <tr onclick={(e) => onRowClick(e, p)} class:archived={p.is_archived}>
                <td>
                  <div class="name-cell">
                    <ProjectSwatch project={p} size={28} />
                    <div class="name">
                      <a href="/projects/{encodeURIComponent(p.key)}">{p.name}</a>
                      {#if p.description}<span class="desc">{p.description}</span>{/if}
                    </div>
                    {#if p.is_archived}<Badge>Archived</Badge>{/if}
                  </div>
                </td>
                <td class="c-key"><span class="mono">{p.key}</span></td>
                <td class="c-lead">
                  {#if p.lead}<span class="lead"><Avatar user={p.lead} size={22} decorative />{p.lead.display_name || p.lead.username}</span>{:else}<span class="muted">No lead</span>{/if}
                </td>
                <td class="c-vis"><span class="vis"><Icon name={vis.icon} size={14} />{vis.label}</span></td>
                <td class="c-role">{#if p.my_role}<Badge tone={p.my_role === 'admin' ? 'accent' : 'neutral'}>{ROLE[p.my_role] ?? p.my_role}</Badge>{/if}</td>
                <td class="c-upd muted">{relativeTime(p.updated_at)}</td>
              </tr>
            {:else}
              <tr>
                <td colspan="6">
                  <EmptyState compact icon="search" title="No projects match “{filter}”">
                    Try a key like PLAT or part of a lead's name.
                    {#snippet actions()}<Button size="sm" onclick={() => (filter = '')}>Clear filter</Button>{/snippet}
                  </EmptyState>
                </td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
  {/if}
</div>

<CreateProjectDialog bind:open={creating} />

<style>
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
  .search > :global(.icon) {
    position: absolute;
    left: 10px;
    top: 50%;
    translate: 0 -50%;
    color: var(--text-muted);
    pointer-events: none;
    z-index: 1;
  }
  .search :global(input.control) {
    padding-left: 32px;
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
