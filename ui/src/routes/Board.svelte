<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { untrack } from 'svelte';
  // A project's boards: `/projects/KEY/boards` opens the last board you
  // used (or the first); `/projects/KEY/boards/ID/:tab` shows one board's
  // Board, Backlog (scrum), Reports and Settings (admins). Issues open in
  // the shared side panel (`?issue=KEY-1`).
  import Badge from '../components/Badge.svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Menu from '../components/Menu.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import IssuePanel from '../issues/IssuePanel.svelte';
  import BoardView from '../boards/BoardView.svelte';
  import Backlog from '../boards/Backlog.svelte';
  import Reports from '../boards/Reports.svelte';
  import BoardSettings from '../boards/BoardSettings.svelte';
  import CreateBoardDialog from '../boards/CreateBoardDialog.svelte';
  import CompleteSprintDialog from '../boards/CompleteSprintDialog.svelte';
  import { api } from '../lib/api.js';
  import { toSearch } from '../lib/issueFilters.js';
  import { sprintDates, sprintTotals } from '../lib/board/sprints.js';
  import { formatPoints } from '../lib/format.js';
  import { tooltip } from '../lib/tooltip.js';
  import { boardCommands, boardHref, rememberBoard, lastBoard } from '../boards/links.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { issueStore } from '../state/issues.svelte.js';
  import { issueUi, openCreateIssue } from '../state/issueUi.svelte.js';
  import { live, liveState } from '../state/live.svelte.js';
  import { nav, navigate, page } from '../state/nav.svelte.js';
  import { projectMeta } from '../state/projectMeta.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import NoProject from './projects/NoProject.svelte';
  import TicketsOff from './projects/TicketsOff.svelte';

  /** @type {{ params: { key: string, board?: string, tab?: string } }} */
  let { params } = $props();

  const meta = $derived(projectMeta(params.key));
  const project = $derived(meta.project);
  const boards = $derived(meta.boards);
  const board = $derived(boards?.find((b) => b.id === params.board) ?? null);
  const scrum = $derived(board?.kind === 'scrum');
  const tabs = $derived(
    board
      ? [
          { id: 'board', label: scrum ? 'Active sprint' : 'Board', icon: 'board' },
          ...(scrum ? [{ id: 'backlog', label: 'Backlog', icon: 'layers' }] : []),
          { id: 'reports', label: 'Reports', icon: 'chart' },
          ...(meta.isAdmin ? [{ id: 'settings', label: 'Settings', icon: 'settings' }] : []),
        ]
      : [],
  );
  const tab = $derived(tabs.some((t) => t.id === params.tab) ? params.tab : 'board');
  /** Whether the side panel is there. */
  let panelOpen = $state(false);
  /** Seen on this visit: losing it means access was lost. */
  let hadAccess = $state(false);
  $effect(() => {
    if (meta.status === 'ready') hadAccess = true;
  });
  const openKey = $derived(nav.query.issue ? String(nav.query.issue).toUpperCase() : null);
  const sprintParam = $derived(nav.query.sprint ? String(nav.query.sprint) : null);

  if (nav.query.issue && untrack(() => meta.ticketsOn)) issueStore.refresh(String(nav.query.issue).toUpperCase()).catch(() => {});

  $effect(() => {
    meta.load();
  });
  $effect(() => meta.follow());
  $effect(() => {
    if (meta.status === 'ready') meta.loadBoards().catch(() => {});
  });
  $effect(() => {
    // Re-applied on every path change: the router clears page titles when the path changes (tabs too).
    void nav.path;
    issueUi.contextProject = meta.key;
    page.project = project?.name ?? '';
    page.title = board?.name ?? '';
    page.missing = meta.status === 'missing';
  });

  // `/boards` alone: open the last board used here, or the first.
  $effect(() => {
    if (params.board || !boards?.length) return;
    const id = lastBoard(meta.key);
    const pick = boards.find((b) => b.id === id) ?? boards[0];
    navigate(boardHref(meta.key, pick.id), { replace: true });
  });
  $effect(() => {
    if (board) rememberBoard(meta.key, board.id);
  });
  // A board created since the list was loaded (elsewhere, or in another tab): refetch the list once.
  let refetchedFor = $state(null);
  const boardsFresh = $derived(!params.board || !!board || refetchedFor === params.board);
  $effect(() => {
    if (!params.board || !boards || board || refetchedFor === params.board) return;
    const id = params.board;
    meta.loadBoards({ force: true }).finally(() => (refetchedFor = id));
  });

  // Sprints of a scrum board, for the header and the complete dialog.
  let sprints = $state.raw([]);
  async function loadSprints() {
    if (!board || board.kind !== 'scrum') return (sprints = []);
    try {
      sprints = await api.get(`/boards/${board.id}/sprints`);
    } catch {
      /* the header just shows less */
    }
  }
  $effect(() => {
    void board?.id;
    void board?.kind;
    loadSprints();
  });
  $effect(() => {
    const id = board?.id;
    if (!id || !project || board.kind !== 'scrum') return;
    return live.subscribe([`project:${project.id}`], (ev) => {
      if (ev.kind === 'resync' || (ev.kind.startsWith('sprint.') && ev.data?.board_id === id)) loadSprints();
    });
  });
  const active = $derived(sprints.filter((s) => s.state === 'active'));
  const shownSprint = $derived(active.find((s) => s.id === sprintParam) ?? active[0] ?? null);
  const canManageSprints = $derived(!!board && meta.hasRole(board.sprint_manager_role) && !writesPaused() && !project?.is_archived);

  // Live totals from the board tab (for the sprint progress bar).
  let boardSnap = $state.raw(null);
  const totals = $derived(boardSnap?.model ? sprintTotals(boardSnap.model) : null);

  let createOpen = $state(false);
  let completeOpen = $state(false);

  function openIssue(key) {
    navigate(`${nav.path}${toSearch({ ...nav.query, issue: key })}`, { scroll: false });
  }
  function closePanel() {
    const { issue: _, ...rest } = nav.query;
    navigate(`${nav.path}${toSearch(rest)}`, { scroll: false });
    document.querySelector(`[data-list] [data-card][aria-current="true"]`)?.focus();
  }
  const tabHref = (id) => boardHref(meta.key, board.id, id === 'board' ? undefined : id);

  const switchItems = $derived([
    ...(boards ?? []).map((b) => ({ label: b.name, icon: b.kind === 'scrum' ? 'flag' : 'board', checked: b.id === board?.id, onSelect: () => navigate(boardHref(meta.key, b.id)) })),
    ...(meta.isAdmin ? [{ separator: true }, { label: 'Create board', icon: 'plus', onSelect: () => (createOpen = true) }] : []),
  ]);

  $effect(() => {
    if (!board) return;
    const group = 'Board';
    const go = (id) => () => navigate(tabHref(id));
    return registerCommands([
      ...boardCommands(meta.key, boards, board.id, navigate),
      ...tabs.filter((t) => t.id !== tab).map((t) => ({ id: `board-tab-${t.id}`, title: `Show ${t.label.toLowerCase()}`, group, icon: t.icon, keywords: `${board.name} board`, run: go(t.id) })),
      ...(meta.isAdmin ? [{ id: 'board-create', title: 'Create board', group, icon: 'plus', keywords: 'new kanban scrum', run: () => (createOpen = true) }] : []),
      ...(scrum && shownSprint && canManageSprints ? [{ id: 'sprint-complete', title: `Complete ${shownSprint.name}`, group, icon: 'check-circle', keywords: 'finish close sprint end', run: () => (completeOpen = true) }] : []),
      ...(scrum && !shownSprint && canManageSprints ? [{ id: 'sprint-start', title: 'Start sprint', group, icon: 'flag', keywords: 'begin plan', run: () => navigate(`${tabHref('backlog')}?start=1`) }] : []),
    ]);
  });

  const liveLabel = $derived({ live: 'Live: changes appear as they happen', connecting: 'Connecting for live updates…', reconnecting: 'Reconnecting… changes will catch up', revoked: 'Live updates stopped', idle: 'Live updates off' }[liveState.status]);
  const progress = $derived(totals?.points ? Math.round((totals.donePoints / totals.points) * 100) : totals?.count ? Math.round((totals.done / totals.count) * 100) : 0);
</script>

<div class="board-page" class:with-panel={panelOpen}>
  {#if meta.status === 'loading' || meta.status === 'idle' || (meta.status === 'ready' && !boards)}
    <div class="head"><Skeleton width="36px" height="36px" radius="10px" /><Skeleton width="260px" height="24px" /></div>
    <Skeleton lines={6} />
  {:else if meta.status === 'missing'}
    <NoProject projectKey={params.key} had={hadAccess} onretry={meta.recheck} />
  {:else if meta.status === 'error'}
    <EmptyState level={1} icon="alert" title="This project didn't load">
      {meta.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => meta.load({ force: true })}>Try again</Button>{/snippet}
    </EmptyState>
  {:else if project && !meta.ticketsOn}
    <TicketsOff projectKey={project.key} name={project.name} isAdmin={meta.isAdmin} />
  {:else if project && boards && !boards.length}
    <EmptyState level={1} icon="board" title="No boards in {project.name} yet">
      Boards show the project's issues as cards in columns. Kanban boards follow the flow of work; Scrum boards plan it into sprints.
      {#snippet actions()}
        {#if meta.isAdmin}<Button variant="primary" icon="plus" onclick={() => (createOpen = true)}>Create a board</Button>{:else}<span class="muted">Ask a project admin to create one.</span>{/if}
      {/snippet}
    </EmptyState>
  {:else if project && params.board && !board && !boardsFresh}
    <Skeleton lines={6} />
  {:else if project && params.board && !board}
    <EmptyState level={1} icon="search" title="This board doesn't exist">
      It may have been deleted, or it belongs to another project.
      {#snippet actions()}<Button href="/projects/{encodeURIComponent(meta.key)}/boards">See {project.name}'s boards</Button>{/snippet}
    </EmptyState>
  {:else if project && board}
    <header class="head">
      <a class="swatch" href="/projects/{encodeURIComponent(meta.key)}" aria-label="{project.name} issues"><ProjectSwatch {project} size={36} /></a>
      <div class="titles">
        <div class="title-row">
          <h1 tabindex="-1">{board.name}</h1>
          <Menu items={switchItems} label="Switch board" placement="bottom-start" triggerClass="switch">
            {#snippet trigger()}<Icon name="chevron-down" size={16} /><span class="visually-hidden">Switch board</span>{/snippet}
          </Menu>
          <Badge>{scrum ? 'Scrum' : 'Kanban'}</Badge>
          <span class="live {liveState.status}" role="img" aria-label={liveLabel} {@attach tooltip(liveLabel)}></span>
        </div>
        <nav class="tabs" aria-label="Board views">
          {#each tabs as t (t.id)}
            <a href={tabHref(t.id)} aria-current={tab === t.id ? 'page' : undefined}><Icon name={t.icon} size={15} />{t.label}</a>
          {/each}
        </nav>
      </div>
      <div class="actions">
        <Button variant="ghost" icon="layers" href="/projects/{encodeURIComponent(meta.key)}">Issues</Button>
        {#if meta.canEdit}
          <Button variant="primary" icon="plus" onclick={() => openCreateIssue({ projectKey: project.key })} {@attach tooltip('Create issue', { shortcut: 'C' })}>Create issue</Button>
        {/if}
      </div>
    </header>
    {#if writesPaused()}<div class="paused"><PausedNote /></div>{/if}

    {#if scrum && tab === 'board' && shownSprint}
      <section class="sprint" aria-label="Active sprint">
        <div class="sprint-main">
          <div class="sprint-title">
            <Icon name="flag" size={15} />
            <strong>{shownSprint.name}</strong>
            {#if active.length > 1}
              <Menu items={active.map((s) => ({ label: s.name, checked: s.id === shownSprint.id, onSelect: () => navigate(`${nav.path}${toSearch({ ...nav.query, sprint: s.id })}`, { replace: true }) }))} label="Show another active sprint" placement="bottom-start" triggerClass="switch">
                {#snippet trigger()}<Icon name="chevron-down" size={14} /><span class="visually-hidden">Show another active sprint</span>{/snippet}
              </Menu>
            {/if}
            <span class="dates">{sprintDates(shownSprint)}</span>
          </div>
          {#if shownSprint.goal}<p class="goal">{shownSprint.goal}</p>{/if}
        </div>
        {#if totals}
          <div class="sprint-progress" aria-label="{progress}% done">
            <div class="bar"><span style:width="{progress}%"></span></div>
            <span class="nums">{totals.done}/{totals.count} done · {formatPoints(totals.donePoints)}/{formatPoints(totals.points)} pts</span>
          </div>
        {/if}
        {#if canManageSprints}<Button size="sm" onclick={() => (completeOpen = true)}>Complete sprint</Button>{/if}
      </section>
    {/if}

    <div class="content" class:fill={tab === 'board'}>
      {#if tab === 'board'}
        {#key board.id + (shownSprint?.id ?? '')}
          <BoardView boardId={board.id} sprintId={active.length > 1 ? (shownSprint?.id ?? null) : sprintParam} {meta} projectId={project.id} {openKey} backlogHref={tabHref('backlog')} onopen={openIssue} onstate={(s) => (boardSnap = s)} />
        {/key}
      {:else if tab === 'backlog'}
        {#key board.id}<Backlog {board} {meta} projectId={project.id} {openKey} onopen={openIssue} onchanged={loadSprints} />{/key}
      {:else if tab === 'reports'}
        {#key board.id}<Reports {board} {sprints} />{/key}
      {:else if tab === 'settings'}
        {#key board.id}<BoardSettings {board} {meta} onchanged={() => meta.loadBoards({ force: true })} />{/key}
      {/if}
    </div>
  {/if}
</div>

<IssuePanel issueKey={openKey} onclose={closePanel} available={meta.status === 'ready' && meta.ticketsOn && !!board} bind:open={panelOpen} />

{#if project}
  <CreateBoardDialog bind:open={createOpen} projectKey={project.key} oncreated={(b) => meta.loadBoards({ force: true }).then(() => navigate(boardHref(meta.key, b.id)))} />
{/if}
{#if shownSprint}
  <CompleteSprintDialog bind:open={completeOpen} sprint={shownSprint} {sprints} {totals} oncompleted={loadSprints} />
{/if}

<style>
  .board-page {
    display: flex;
    flex-direction: column;
    height: calc(100dvh - var(--topbar-height));
    padding: var(--space-5) var(--space-6) 0;
    box-sizing: border-box;
  }
  @media (min-width: 1280px) {
    .board-page.with-panel {
      padding-right: calc(var(--panel-w) + var(--space-4));
    }
  }
  .head {
    display: flex;
    align-items: flex-start;
    flex-wrap: wrap;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .swatch {
    margin-top: 2px;
    border-radius: 10px;
  }
  .titles {
    flex: 1;
    /* Narrow (the issue panel is open): the actions wrap below rather than squeeze the title and tabs. */
    min-width: min(100%, 380px);
  }
  .title-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  h1 {
    margin: 0;
    font-size: var(--text-2xl);
    letter-spacing: -0.02em;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .head :global(.switch),
  .sprint :global(.switch) {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .head :global(.switch:hover),
  .sprint :global(.switch:hover) {
    background: var(--surface-2);
    color: var(--text);
  }
  .tabs {
    display: flex;
    gap: var(--space-1);
    margin-top: var(--space-2);
    overflow-x: auto;
    scrollbar-width: none;
  }
  .tabs a {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1) var(--space-2-5);
    border-radius: var(--radius-md);
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-decoration: none;
    white-space: nowrap;
  }
  .tabs a:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .tabs a[aria-current='page'] {
    background: var(--surface-3);
    color: var(--text);
    font-weight: var(--weight-medium);
  }
  .actions {
    display: flex;
    gap: var(--space-2);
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
  }
  .live.revoked {
    background: var(--danger);
  }
  .paused {
    margin-bottom: var(--space-3);
  }
  .sprint {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin-bottom: var(--space-3);
    padding: var(--space-2-5) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .sprint-main {
    flex: 1;
    min-width: 0;
  }
  .sprint-title {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    font-size: var(--text-sm);
  }
  .dates {
    margin-left: var(--space-1-5);
    color: var(--text-muted);
  }
  .goal {
    margin: 2px 0 0;
    overflow: hidden;
    color: var(--text-muted);
    font-size: var(--text-sm);
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .sprint-progress {
    display: grid;
    gap: 4px;
    width: 220px;
  }
  .bar {
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--surface-3);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
    transition: width var(--dur-3) var(--ease-out);
  }
  .nums {
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .content {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
  }
  .content:not(.fill) {
    overflow: auto;
    padding-bottom: var(--space-8);
  }
  .muted {
    color: var(--text-muted);
  }
  @media (max-width: 900px) {
    .board-page {
      padding: var(--space-4) var(--space-4) 0;
    }
    .actions :global(.btn-ghost) {
      display: none;
    }
    .sprint {
      flex-wrap: wrap;
      gap: var(--space-2);
    }
    .sprint-progress {
      width: 100%;
    }
  }
  /* Phones: one compact header row of title and actions, then the tabs. */
  @media (max-width: 560px) {
    .board-page {
      padding: var(--space-3) var(--space-3) 0;
    }
    .swatch {
      display: none;
    }
    h1 {
      font-size: var(--text-xl);
    }
    .titles {
      min-width: 0;
    }
    .head {
      flex-wrap: nowrap;
      margin-bottom: var(--space-2);
    }
    /* Create issue as an icon; the issue list is one tap away in the sidebar. */
    .actions :global(.label),
    .actions :global(a) {
      display: none;
    }
    .sprint .goal {
      display: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .bar span {
      transition: none;
    }
  }
</style>
