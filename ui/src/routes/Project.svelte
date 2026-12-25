<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { MISSING_PROJECT } from '../lib/projects.js';
  // A project's home: its issues, filterable and sortable through the URL,
  // editable in place, live over SSE. Opening an issue shows it in a side
  // panel (`?issue=KEY-1`) so you keep your place in the list.
  import { tick, untrack } from 'svelte';
  import { createAnnouncer } from '../lib/announce.js';
  import Button from '../components/Button.svelte';
  import Badge from '../components/Badge.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Icon from '../components/Icon.svelte';
  import FilterBar from '../issues/list/FilterBar.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import { writesPaused } from '../state/instance.svelte.js';
  import IssueTable from '../issues/list/IssueTable.svelte';
  import BulkBar from '../issues/list/BulkBar.svelte';
  import IssuePanel from '../issues/IssuePanel.svelte';
  import { api } from '../lib/api.js';
  import { createIssueList } from '../lib/issueList.js';
  import { activeCount, emptyFilters, filtersToQuery, parseFilters, toSearch } from '../lib/issueFilters.js';
  import { fieldsPhrase } from '../lib/activityText.js';
  import { ISSUE_KEYS } from '../lib/issueKeys.js';
  import { errorText, issueStore } from '../state/issues.svelte.js';
  import { setField } from '../issues/actions.js';
  import { issueUi, openCreateIssue } from '../state/issueUi.svelte.js';
  import { live, liveState } from '../state/live.svelte.js';
  import { nav, navigate, page } from '../state/nav.svelte.js';
  import { projectMeta } from '../state/projectMeta.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { session } from '../state/session.svelte.js';
  import TicketsOff from './projects/TicketsOff.svelte';
  import { pagesHref } from '../lib/pages/paths.js';
  import { tooltip } from '../lib/tooltip.js';
  import { boardCommands, boardHref, lastBoard } from '../boards/links.js';

  /** @type {{ params: { key: string } }} */
  let { params } = $props();

  const meta = $derived(projectMeta(params.key));
  const project = $derived(meta.project);
  const filters = $derived(parseFilters(nav.query));
  // Only real filter changes rebuild the list (opening an issue changes the URL too).
  const filterKey = $derived(JSON.stringify(filters));
  const openKey = $derived(nav.query.issue ? String(nav.query.issue).toUpperCase() : null);

  // Primitives: the list is rebuilt only when these change, never because the
  // project or member data reloaded (live edits, reconnects).
  const projectKey = $derived(meta.key);
  const projectId = $derived(project?.id ?? null);
  const ticketsOn = $derived(meta.ticketsOn);
  const me = $derived(session.user?.id ?? null);

  let snap = $state.raw({ items: [], status: 'loading', error: null, loadingMore: false, hasMore: false, highlights: new Map(), outOfFilter: new Set() });
  let list = $state.raw(null);
  /** Seen this project before on this visit: losing it means access was lost. */
  let hadAccess = $state(false);
  $effect(() => {
    if (meta.status === 'ready') hadAccess = true;
  });
  const announcer = createAnnouncer({ set: (t) => (announce = t) });
  $effect(() => () => announcer.dispose());
  let selected = $state.raw(new Set());
  let activeId = $state(null);
  let announce = $state('');
  /** @type {any} */ let table = $state();
  /** @type {any} */ let filterBar = $state();
  /** @type {any} */ let bulkBar = $state();

  // A deep link to an issue: ask for it first, before everything else on
  // the page (the panel joins this request).
  if (nav.query.issue && untrack(() => meta.ticketsOn)) issueStore.refresh(String(nav.query.issue).toUpperCase()).catch(() => {});

  $effect(() => {
    meta.load();
  });
  $effect(() => meta.follow());
  // Without tickets, a project opens on its pages.
  $effect(() => {
    if (meta.status === 'ready' && !ticketsOn && meta.pagesOn) navigate(pagesHref({ project: projectKey }), { replace: true });
  });
  // The project's boards: the Boards button and "Go to board …" in the palette.
  $effect(() => {
    if (meta.status === 'ready') meta.loadBoards().catch(() => {});
  });
  $effect(() => registerCommands(boardCommands(meta.key, meta.boards, null, navigate)));
  $effect(() => {
    issueUi.contextProject = meta.key;
    void nav.path; // the router clears page titles on every path change
    if (project) page.title = project.name;
    page.missing = meta.status === 'missing';
  });

  // Build the list for the current filters. It loads at once, in parallel
  // with the project details; a resync later refreshes it in place.
  $effect(() => {
    if (!ticketsOn) return;
    const f = JSON.parse(filterKey);
    const l = createIssueList({
      api,
      store: issueStore,
      path: `/projects/${encodeURIComponent(projectKey)}/issues`,
      filters: f,
      me,
      onChange: (s) => (snap = s),
      onActivity: ({ issue, actorId, kind, fields, removed }) => {
        const u = meta.user(actorId);
        const name = u ? u.display_name || u.username : 'Someone';
        const text =
          kind === 'issue.created' ? `${name} created ${issue.key}` : kind === 'issue.deleted' ? `${name} deleted ${issue.key}` : `${name} changed ${fieldsPhrase(fields)} of ${issue.key}${removed ? '; it no longer matches your filters' : ''}`;
        announcer.say(text, name);
      },
    });
    untrack(() => {
      list = l;
      selected = new Set();
      activeId = null;
    });
    l.load();
    return () => {
      l.destroy();
      untrack(() => {
        if (list === l) list = null;
      });
    };
  });

  // Live updates for the current list (one stream for the whole tab).
  $effect(() => {
    const l = list;
    if (!l || !projectId) return;
    return live.subscribe([`project:${projectId}`], (ev) => l.handle(ev));
  });

  function setFilters(f) {
    navigate(`${nav.path}${toSearch(filtersToQuery(f, nav.query))}`, { replace: true, scroll: false });
  }

  function openIssue(key) {
    const found = snap.items.find((x) => x.key === key);
    if (found) activeId = found.id;
    navigate(`${nav.path}${toSearch({ ...nav.query, issue: key })}`, { scroll: false });
  }

  function closePanel() {
    const { issue: _, ...rest } = nav.query;
    navigate(`${nav.path}${toSearch(rest)}`, { scroll: false });
    tick().then(() => table?.focus());
  }

  // The cursor follows the open issue, however it was opened (deep link,
  // palette, a sub-issue link), so j/k continue from there.
  $effect(() => {
    const key = openKey;
    const found = key && snap.items.find((x) => x.key === key);
    if (found && untrack(() => activeId) !== found.id) untrack(() => table?.cursorTo(found.id));
  });

  function step(delta) {
    const issue = table?.move(delta);
    if (issue && openKey) navigate(`${nav.path}${toSearch({ ...nav.query, issue: issue.key })}`, { replace: true, scroll: false });
    else table?.focus();
  }

  // List shortcuts. Field shortcuts act on the active row; the open issue's
  // panel registers the same ids afterwards and takes over while it's open.
  $effect(() => {
    if (!ticketsOn) return;
    const group = 'Issue list';
    // With a selection, field shortcuts change every selected issue.
    const onRow = (field) => () => (selected.size && meta.canEdit ? bulkBar?.show(field) : openKey ? null : table?.editActive(field));
    return registerCommands([
      { id: 'list-next', title: 'Next issue', group, keys: ISSUE_KEYS.next, palette: false, run: () => step(1) },
      { id: 'list-prev', title: 'Previous issue', group, keys: ISSUE_KEYS.prev, palette: false, run: () => step(-1) },
      { id: 'list-open', title: 'Open the highlighted issue', group, keys: ISSUE_KEYS.open, palette: false, bind: false, run: () => {} },
      { id: 'list-select', title: 'Select or deselect issue', group, keys: ISSUE_KEYS.select, palette: false, run: () => table?.toggleSelect() },
      { id: 'list-extend', title: 'Extend the selection to here', group, keys: `shift+${ISSUE_KEYS.select}`, palette: false, run: () => table?.extendSelect() },
      { id: 'list-select-all', title: 'Select all loaded issues', group, keys: 'mod+a', icon: 'check-square', keywords: 'bulk everything', run: () => table?.selectAll() },
      { id: 'list-search', title: 'Search issues', group, keys: ISSUE_KEYS.filter, icon: 'filter', keywords: 'filter find', run: () => filterBar?.focusSearch() },
      { id: 'list-close', title: 'Close issue or clear selection', group, keys: 'escape', palette: false, run: onEscape },
      { id: 'list-mine', title: 'Show issues assigned to me', group: 'Issue list', icon: 'user', keywords: 'my filter', run: () => setFilters({ ...emptyFilters(), assignee: ['me'] }) },
      { id: 'issue-status', title: 'Change status', group, keys: ISSUE_KEYS.status, icon: 'pencil', palette: false, run: onRow('status') },
      { id: 'issue-assign', title: 'Change assignee', group, keys: ISSUE_KEYS.assign, icon: 'pencil', palette: false, run: onRow('assignee') },
      { id: 'issue-priority', title: 'Change priority', group, keys: ISSUE_KEYS.priority, icon: 'pencil', palette: false, run: onRow('priority') },
      { id: 'issue-labels', title: 'Change labels', group, keys: ISSUE_KEYS.labels, icon: 'pencil', palette: false, run: onRow('labels') },
      { id: 'issue-assign-me', title: 'Assign to me', group, keys: ISSUE_KEYS.assignMe, icon: 'user', palette: false, run: assignActiveToMe },
    ]);
  });
  $effect(() => {
    if (!meta.isAdmin) return;
    return registerCommands([
      { id: 'project-export', title: `Export project ${meta.key}`, group: 'Actions', icon: 'download', keywords: 'download archive backup data', run: () => navigate(`/projects/${encodeURIComponent(meta.key)}/settings#export`) },
      { id: 'project-settings', title: 'Open project settings', group: 'Navigation', icon: 'settings', keywords: 'members statuses workflow types archive', run: () => navigate(`/projects/${encodeURIComponent(meta.key)}/settings`) }]);
  });

  function onEscape() {
    if (openKey) closePanel();
    else if (selected.size) selected = new Set();
  }

  function assignActiveToMe() {
    const issue = snap.items.find((x) => x.id === activeId);
    if (!issue || openKey || !meta.canEdit || issue.assignee?.id === session.user?.id) return;
    setField(meta, issue, 'assignee', session.user.id);
  }

  const selectedKeys = $derived(snap.items.filter((i) => selected.has(i.id)).map((i) => i.key));
  const filtered = $derived(activeCount(filters) > 0);
  const countText = $derived(`${snap.items.length}${snap.hasMore ? '+' : ''} ${snap.items.length === 1 && !snap.hasMore ? 'issue' : 'issues'}`);
  const liveLabel = $derived({ live: 'Live: changes appear as they happen', connecting: 'Connecting for live updates…', reconnecting: 'Reconnecting… changes will catch up', revoked: 'Live updates stopped', idle: 'Live updates off' }[liveState.status]);
</script>

<div class="project-root" class:with-panel={!!openKey}>
<div class="page page--wide project-page" class:with-panel={!!openKey}>
  <div class="visually-hidden" aria-live="polite" aria-atomic="true">{announce}</div>

  {#if meta.status === 'loading' || meta.status === 'idle'}
    <div class="head">
      <Skeleton width="44px" height="44px" radius="12px" />
      <div class="grow"><Skeleton width="220px" height="24px" /><div style="height:8px"></div><Skeleton width="340px" /></div>
    </div>
    <Skeleton lines={8} />
  {:else if meta.status === 'missing'}
    <div class="panel">
      {#if hadAccess}
        <EmptyState level={1} icon="lock" title="You no longer have access to this project">
          You were removed from {params.key}, or it became private. Ask a project admin if you still need it.
          {#snippet actions()}<Button href="/projects">See your projects</Button>{/snippet}
        </EmptyState>
      {:else}
      <EmptyState level={1} icon="search" title="No project called {params.key}">
        {MISSING_PROJECT}
        {#snippet actions()}<Button href="/projects">See all projects</Button>{/snippet}
      </EmptyState>
      {/if}
    </div>
  {:else if meta.status === 'error'}
    <div class="panel">
      <EmptyState level={1} icon="alert" title="This project didn’t load">
        {meta.error}
        {#snippet actions()}<Button icon="refresh" onclick={() => meta.load({ force: true })}>Try again</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if project}
    <header class="head">
      <ProjectSwatch {project} size={44} />
      <div class="grow">
        <div class="title-row">
          <h1 tabindex="-1">{project.name}</h1>
          <span class="mono key">{project.key}</span>
          {#if project.is_archived}<Badge>Archived</Badge>{/if}
          <span class="live {liveState.status}" role="img" aria-label={liveLabel} {@attach tooltip(liveLabel)}></span>
        </div>
        {#if project.description}<p class="desc">{project.description}</p>{/if}
        {#if writesPaused()}
          <PausedNote />
        {:else if !meta.canEdit}
          <p class="readonly-note"><Icon name="eye" size={14} />{project.is_archived ? 'Archived: everything here is read-only.' : 'You can view this project but not change it. Ask an admin to make you a member.'}</p>
        {/if}
      </div>
      <div class="actions">
        {#if ticketsOn && (meta.boards?.length || meta.isAdmin)}
          <Button variant="secondary" icon="board" href={boardHref(project.key, meta.boards?.some((b) => b.id === lastBoard(project.key)) ? lastBoard(project.key) : undefined)} {@attach tooltip('Open board', { shortcut: 'G B' })}>Boards</Button>
        {/if}
        {#if meta.pagesOn}
          <Button variant="secondary" icon="page" href={pagesHref({ project: project.key })} {@attach tooltip('Open pages', { shortcut: 'G D' })}>Pages</Button>
        {/if}
        {#if meta.isAdmin}
          <IconButton icon="settings" label="Project settings" variant="secondary" onclick={() => navigate(`/projects/${encodeURIComponent(project.key)}/settings`)} />
        {/if}
        {#if ticketsOn && meta.canEdit}
          <Button variant="primary" icon="plus" onclick={() => openCreateIssue({ projectKey: project.key })} {@attach tooltip('Create issue', { shortcut: 'C' })}>Create issue</Button>
        {/if}
      </div>
    </header>

    {#if !ticketsOn}
    <div class="panel"><TicketsOff projectKey={project.key} name={project.name} isAdmin={meta.isAdmin} level={2} /></div>
    {:else}
    <FilterBar bind:this={filterBar} {filters} {meta} onchange={setFilters} />

    <div class="meta-row">
      <span class="count" aria-live="polite">{snap.status === 'ready' ? countText : ''}</span>
      {#if snap.items.length}<span class="hint"><Kbd keys="j" subtle /><Kbd keys="k" subtle /> move, <Kbd keys="enter" subtle /> open, <Kbd keys="x" subtle /> select</span>{/if}
    </div>

    {#if snap.status === 'loading'}
      <div class="panel loading" aria-busy="true" aria-label="Loading issues">
        {#each { length: 8 } as _, i (i)}
          <div class="sk-row"><Skeleton width="16px" height="16px" /><Skeleton width="60px" /><Skeleton width="{40 + ((i * 17) % 45)}%" /><Skeleton width="80px" height="20px" /></div>
        {/each}
      </div>
    {:else if snap.status === 'invalid'}
      <div class="panel">
        <EmptyState icon="filter" title="A filter no longer exists">
          This view filters on a status, type or person that was removed or renamed ({errorText(snap.error)}).
          {#snippet actions()}<Button onclick={() => setFilters({ ...emptyFilters(), order: filters.order })}>Clear filters</Button>{/snippet}
        </EmptyState>
      </div>
    {:else if snap.status === 'error'}
      <div class="panel">
        <EmptyState icon="alert" title="Issues didn’t load">
          {snap.error?.message}
          {#snippet actions()}<Button icon="refresh" onclick={() => list?.load()}>Try again</Button>{/snippet}
        </EmptyState>
      </div>
    {:else if !snap.items.length}
      <div class="panel">
        {#if filtered}
          <EmptyState icon="search" title="No issues match these filters">
            Try fewer filters, or search for different words.
            {#snippet actions()}<Button onclick={() => setFilters({ ...emptyFilters(), order: filters.order })}>Clear filters</Button>{/snippet}
          </EmptyState>
        {:else}
          <EmptyState icon="ticket" title="No issues yet">
            Issues in {project.key} are numbered {project.key}-1, {project.key}-2 and so on.
            {#snippet actions()}
              {#if meta.canEdit}<Button variant="primary" icon="plus" onclick={() => openCreateIssue({ projectKey: project.key })}>Create the first issue</Button>{/if}
            {/snippet}
          </EmptyState>
        {/if}
      </div>
    {:else}
      <IssueTable
        bind:this={table}
        bind:selected
        bind:activeId
        items={snap.items}
        highlights={snap.highlights}
        outOfFilter={snap.outOfFilter}
        {meta}
        {openKey}
        hasMore={snap.hasMore}
        loadingMore={snap.loadingMore}
        onloadmore={() => list?.loadMore()}
        onopen={openIssue}
        label="Issues in {project.name}"
      />
    {/if}
    {/if}
  {/if}
</div>

<!-- The panel loads its issue alongside the project details, not after them. -->
{#if openKey && ticketsOn && meta.status !== 'missing' && meta.status !== 'error'}
  <IssuePanel issueKey={openKey} onclose={closePanel} />
{/if}

{#if selectedKeys.length && ticketsOn && meta.canEdit}
  <BulkBar bind:this={bulkBar} keys={selectedKeys} {meta} onclear={() => (selected = new Set())} />
{/if}
</div>

<style>
  @media (min-width: 1280px) {
    .project-root.with-panel {
      --bulk-offset: var(--panel-w);
    }
    .project-page.with-panel {
      padding-right: calc(var(--panel-w) + var(--space-6));
    }
  }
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
  .title-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .title-row h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .key {
    color: var(--text-muted);
  }
  .desc {
    color: var(--text-muted);
    margin-top: var(--space-1);
    max-width: 70ch;
  }
  .readonly-note {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-top: var(--space-2);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .actions :global(.icon-btn) {
    flex: none;
  }
  .live {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-faint);
  }
  .live.live {
    background: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .live.connecting,
  .live.reconnecting {
    background: var(--warn);
    animation: blink 1.2s var(--ease-in-out) infinite;
  }
  .live.revoked {
    background: var(--danger);
  }
  @keyframes blink {
    50% {
      opacity: 0.3;
    }
  }
  .meta-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    min-height: 22px;
    margin-bottom: var(--space-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .count {
    font-variant-numeric: tabular-nums;
  }
  .hint {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  .loading {
    padding: var(--space-2) var(--space-4);
  }
  .sk-row {
    display: grid;
    grid-template-columns: 16px 60px 1fr 80px;
    gap: var(--space-4);
    align-items: center;
    height: 42px;
  }
  @media (max-width: 900px) {
    .hint {
      display: none;
    }
  }
  @media (max-width: 720px) {
    .head {
      flex-wrap: wrap;
    }
    .actions {
      width: 100%;
    }
  }
  /* All four in one row on a phone, if they fit. */
  @media (max-width: 420px) {
    .actions {
      flex-wrap: wrap;
    }
    .actions :global(.btn) {
      padding-inline: var(--space-2);
    }
  }
</style>
