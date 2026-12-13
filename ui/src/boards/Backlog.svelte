<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Sprint planning: the open sprints, then the backlog. Drag issues (or
  // use the keyboard: Space, arrows, Space) into a sprint, between sprints
  // or back to the backlog, and in order within a list. Sprints are created,
  // edited, started and deleted here; capacity is shown against the team's
  // recent velocity.
  import { untrack } from 'svelte';
  import Badge from '../components/Badge.svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Menu from '../components/Menu.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import CardList from './CardList.svelte';
  import QuickFilters from './QuickFilters.svelte';
  import SprintDialog from './SprintDialog.svelte';
  import { api } from '../lib/api.js';
  import { asBoardModel, BACKLOG, createBacklogStore } from '../lib/board/backlog.js';
  import { filterModel, toModelTarget } from '../lib/board/model.js';
  import { matchesQuick, parseQuick } from '../lib/board/quickFilters.js';
  import { capacityNote, sprintDates } from '../lib/board/sprints.js';
  import { formatCount, formatPoints } from '../lib/format.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { errorText } from '../state/issues.svelte.js';
  import { live } from '../state/live.svelte.js';
  import { nav, navigate } from '../state/nav.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { toSearch } from '../lib/issueFilters.js';
  import { DragSurface } from './dragSurface.svelte.js';
  import { ROW_HEIGHT } from './density.svelte.js';

  /** @type {{ board: any, meta: any, projectId: string, openKey: string|null, onopen: (key: string) => void, onchanged?: () => void }} */
  let { board, meta, projectId, openKey, onopen, onchanged } = $props();

  const ROW = ROW_HEIGHT.compact;
  let snap = $state.raw({ status: 'loading', lists: [], lookups: {}, filterApplied: true, error: null, loadingMore: false });
  /** @type {ReturnType<typeof createBacklogStore>|null} */ let store = null;
  $effect(() => {
    const s = createBacklogStore({ api, boardId: board.id, onChange: (v) => (snap = v) });
    store = s;
    s.load();
    return () => s.destroy();
  });
  $effect(() => {
    const s = store;
    if (!s || !projectId) return;
    return live.subscribe([`project:${projectId}`], (ev) => s.handle(ev));
  });

  let velocity = $state.raw(null);
  $effect(() => {
    api.get(`/boards/${board.id}/velocity`).then((v) => (velocity = v), () => {});
  });

  const me = $derived(session.user?.id ?? null);
  const quick = $derived(parseQuick(nav.query));
  const full = $derived({ ...asBoardModel(snap.lists), lookups: snap.lookups });
  const display = $derived(filterModel(full, (c) => matchesQuick(quick, c, me)));
  const canEdit = $derived(meta.canEdit);
  const canManage = $derived(meta.hasRole(board.sprint_manager_role) && !writesPaused() && !meta.project?.is_archived);
  const hasActive = $derived(snap.lists.some((l) => l.sprint?.state === 'active'));
  const instructionsId = `backlog-help-${Math.random().toString(36).slice(2, 8)}`;

  const find = (id) => {
    for (const l of snap.lists) {
      const c = l.cards.find((x) => x.id === id);
      if (c) return c;
    }
    return null;
  };
  const listName = (id) => snap.lists.find((l) => l.id === id)?.sprint?.name ?? 'Backlog';

  const surface = new DragSurface({
    display: () => display,
    findCard: find,
    canMove: () => canEdit,
    lockedMessage: () => (meta.canContribute ? 'Changes are paused right now.' : 'You can view this backlog but not plan it.'),
    rowHeight: () => ROW,
    hold: () => store?.hold(),
    release: () => store?.release(),
    open: (card) => onopen(card.key),
    noun: ['issue', 'issues'],
    describe: (m, s) => {
      const total = surface.shownCards('all', s.target.lane, s.ids).length + 1;
      return `${listName(s.target.lane)}, position ${s.target.index + 1} of ${total}`;
    },
    drop: async (ids, shown) => {
      const t = toModelTarget(full, display, shown, ids);
      await move(ids, { list: t.lane, index: t.index });
    },
  });
  $effect(() => () => surface.destroy());
  $effect(() => {
    void display;
    untrack(() => surface.syncFocus());
  });

  async function move(ids, target) {
    if (!store) return;
    const keys = ids.map((id) => find(id)?.key).filter(Boolean);
    const r = await store.move(ids, target);
    const label = keys.length > 1 ? `${keys.length} issues` : keys[0];
    if (!r.ok) {
      if (!r.error?.blocked && !r.error?.maintenance && !r.error?.identityChanged) toast.error(`${label} wasn't moved: ${r.message}`);
      return surface.say(`Not moved: ${r.message}`);
    }
    surface.say(`Moved ${label} to ${listName(target.list)}.`);
    onchanged?.();
  }

  // ---------------------------------------------------------------- sprints

  let dialog = $state({ open: false, mode: 'edit', sprint: null, planned: null });
  const openDialog = (mode, list) => (dialog = { open: true, mode, sprint: list.sprint, planned: { count: list.count, points: list.points } });

  let creating = $state(false);
  async function createSprint() {
    creating = true;
    try {
      const s = await api.post(`/boards/${board.id}/sprints`, {});
      toast.success(`${s.name} created`);
      await store?.load();
      onchanged?.();
    } catch (e) {
      toast.error(`The sprint wasn't created: ${errorText(e)}`);
    } finally {
      creating = false;
    }
  }

  async function deleteSprint(sprint) {
    const yes = await confirmAction({ title: `Delete ${sprint.name}?`, body: 'Its issues go back to the backlog. Nothing else changes.', confirmLabel: 'Delete sprint', danger: true });
    if (!yes) return;
    try {
      await api.delete(`/sprints/${sprint.id}`);
      toast.success(`${sprint.name} deleted`);
      await store?.load();
      onchanged?.();
    } catch (e) {
      toast.error(`${sprint.name} wasn't deleted: ${errorText(e)}`);
    }
  }

  const canStart = (l) => l.sprint?.state === 'future' && canManage && (!hasActive || board.allow_parallel_sprints);
  const sprintMenu = (l) => [
    ...(l.sprint.state === 'future' ? [{ label: 'Edit sprint', icon: 'pencil', disabled: !canEdit, onSelect: () => openDialog('edit', l) }] : [{ label: 'Edit sprint', icon: 'pencil', disabled: !canManage, onSelect: () => openDialog('edit', l) }]),
    ...(l.sprint.state === 'future' && meta.isAdmin ? [{ label: 'Delete sprint', icon: 'trash', danger: true, onSelect: () => deleteSprint(l.sprint) }] : []),
  ];

  // `?start=1` (the "Start sprint" command): open the start dialog for the next sprint.
  $effect(() => {
    if (nav.query.start !== '1' || snap.status !== 'ready') return;
    const next = snap.lists.find((l) => canStart(l));
    untrack(() => {
      const { start: _, ...rest } = nav.query;
      navigate(`${nav.path}${toSearch(rest)}`, { replace: true, scroll: false });
      if (next) openDialog('start', next);
      else toast.info(hasActive && !board.allow_parallel_sprints ? 'A sprint is already active. Complete it first.' : 'Create a sprint to start.');
    });
  });

  $effect(() => {
    const next = snap.lists.find((l) => canStart(l));
    return registerCommands([
      // Documented in the ? overlay; the lists handle these keys themselves.
      { id: 'backlog-arrows', title: canEdit ? 'Move between issues, or move a picked-up issue' : 'Move between issues', group: 'Backlog', keys: 'arrowdown', palette: false, bind: false, run: () => {} },
      { id: 'backlog-open', title: 'Open the issue', group: 'Backlog', keys: 'enter', palette: false, bind: false, run: () => {} },
      ...(canEdit
        ? [
            { id: 'backlog-move', title: 'Pick up the issue, then drop it (into a sprint or back)', group: 'Backlog', keys: 'space', palette: false, bind: false, run: () => {} },
            { id: 'backlog-select', title: 'Select the issue (to move several)', group: 'Backlog', keys: 'x', palette: false, bind: false, run: () => {} },
            { id: 'backlog-cancel', title: 'Cancel a move or clear the selection', group: 'Backlog', keys: 'escape', palette: false, bind: false, run: () => {} },
          ]
        : []),
      ...(canEdit ? [{ id: 'sprint-create', title: 'Create sprint', group: 'Board', icon: 'plus', keywords: 'new plan', run: createSprint }] : []),
      ...(next ? [{ id: 'sprint-start', title: `Start ${next.sprint.name}`, group: 'Board', icon: 'flag', keywords: 'begin sprint', run: () => openDialog('start', next) }] : []),
    ]);
  });

  const drag = $derived(surface.drag);
</script>

<div class="visually-hidden" aria-live="assertive" aria-atomic="true">{surface.announce}</div>
<p id={instructionsId} class="visually-hidden">
  {canEdit ? 'Press Space to pick up the issue, arrow keys to move it between lists, Space to drop, Escape to cancel. X selects it, to move several. ' : ''}Enter opens the issue.
</p>

{#if snap.status === 'loading'}
  <div aria-busy="true" aria-label="Loading backlog"><Skeleton lines={10} /></div>
{:else if snap.status === 'error' || snap.status === 'missing'}
  <EmptyState level={2} icon="alert" title="The backlog didn't load">
    {errorText(snap.error)}
    {#snippet actions()}<Button icon="refresh" onclick={() => store?.load()}>Try again</Button>{/snippet}
  </EmptyState>
{:else}
  <QuickFilters model={full} {quick} selection={surface.selection} onclearselection={surface.clearSelection} showDensity={false} />
  <!-- The container takes the keys of a keyboard move while it holds focus. -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="backlog" bind:this={surface.root} role="region" aria-label="Backlog and sprints" tabindex="-1" onpointerdown={surface.pointer.pointerdown} onkeydown={surface.onRootKey}>
    {#each snap.lists as l (l.id)}
      {@const s = l.sprint}
      <section class="list" class:active={s?.state === 'active'} aria-labelledby="list-{l.id}">
        <header class="list-head" data-drop>
          <div class="list-title">
            <Icon name={s ? 'flag' : 'layers'} size={15} />
            <h2 id="list-{l.id}">{s ? s.name : 'Backlog'}</h2>
            {#if s?.state === 'active'}<Badge tone="accent">Active</Badge>{:else if s}<Badge>Planned</Badge>{/if}
            {#if s}<span class="dates">{sprintDates(s)}</span>{/if}
            <span class="stats">{formatCount(s ? l.count : l.total)} {(s ? l.count : l.total) === 1 ? 'issue' : 'issues'} · {formatPoints(l.points)} pts</span>
            <span class="grow"></span>
            {#if s}
              {@const note = s.state === 'future' ? capacityNote(l.points, velocity) : null}
              {#if note}<span class="capacity {note.tone}"><Icon name={note.tone === 'warn' ? 'alert' : 'chart'} size={13} />{note.text}</span>{/if}
              {#if canStart(l)}<Button size="sm" variant="primary" onclick={() => openDialog('start', l)}>Start sprint</Button>{/if}
              {#if s.state === 'active'}<Button size="sm" href="/projects/{encodeURIComponent(meta.key)}/boards/{board.id}">Open board</Button>{/if}
              {#if sprintMenu(l).length}
                <Menu items={sprintMenu(l)} label="{s.name} actions" triggerClass="more">
                  {#snippet trigger()}<Icon name="more" size={16} />{/snippet}
                </Menu>
              {/if}
            {:else if canEdit}
              <Button size="sm" icon="plus" loading={creating} onclick={createSprint}>Create sprint</Button>
            {/if}
          </div>
          {#if s?.goal}<p class="goal">{s.goal}</p>{/if}
        </header>
        <CardList
          cards={surface.shownCards('all', l.id, drag?.ids ?? [])}
          col="all"
          lane={l.id}
          label={s ? s.name : 'Backlog'}
          lookups={snap.lookups}
          density="compact"
          rowHeight={ROW}
          slot={surface.slotFor('all', l.id)}
          count={s ? l.count : l.total}
          hasMore={!!l.next}
          loadingMore={snap.loadingMore}
          onloadmore={() => store?.loadMore()}
          selection={surface.selection}
          {openKey}
          flash={new Set()}
          focusId={surface.focusId}
          describedby={instructionsId}
          movable={canEdit}
          emptyText={s ? (canEdit ? 'Drag issues here from the backlog to plan this sprint.' : 'No issues planned yet.') : 'The backlog is empty: everything is planned.'}
          onopen={surface.onCardClick}
          onkeydown={surface.onCardKey}
          onfocus={surface.onCardFocus}
        />
      </section>
    {/each}
  </div>
{/if}

<SprintDialog bind:open={dialog.open} mode={dialog.mode} sprint={dialog.sprint} planned={dialog.planned} {velocity} onsaved={() => (store?.load(), onchanged?.())} />

<style>
  .backlog {
    display: grid;
    gap: var(--space-4);
    max-width: 1080px;
  }
  .backlog:focus {
    outline: none;
  }
  .list {
    padding: var(--space-2) var(--space-2) var(--space-1);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .list.active {
    border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  }
  .list-head {
    padding: var(--space-1-5) var(--space-2) var(--space-2);
  }
  .list-title {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    min-height: 30px;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }
  .dates,
  .stats {
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  .grow {
    flex: 1;
  }
  .capacity {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .capacity.warn {
    color: var(--warn);
  }
  .goal {
    margin: var(--space-1) 0 0 calc(15px + var(--space-2));
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .list-head :global(.more) {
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
  .list-head :global(.more:hover) {
    background: var(--surface-2);
    color: var(--text);
  }
</style>
