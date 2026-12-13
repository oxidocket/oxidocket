<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Search: OQL across every project you can see. The URL holds the query
  // last run (`?oql=`), or a saved filter to run (`?filter=`), the open issue
  // and the editor mode, so a search is a link. Results use the issue table
  // and side panel of the issues screens and stay live.
  import { tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import IssueTable from '../issues/list/IssueTable.svelte';
  import IssuePanel from '../issues/IssuePanel.svelte';
  import OqlEditor from '../search/OqlEditor.svelte';
  import OqlHelp from '../search/OqlHelp.svelte';
  import BasicBuilder from '../search/BasicBuilder.svelte';
  import SaveFilterDialog from '../search/SaveFilterDialog.svelte';
  import Prose from '../search/Prose.svelte';
  import { deleteFilter, getFilter, saveFilter, setStar, sharedWith } from '../search/filters.js';
  import { api } from '../lib/api.js';
  import { createAnnouncer } from '../lib/announce.js';
  import { fieldsPhrase } from '../lib/activityText.js';
  import { createIssueList } from '../lib/issueList.js';
  import { emptyFilters } from '../lib/issueFilters.js';
  import { ISSUE_KEYS } from '../lib/issueKeys.js';
  import { emptyBasic, fromOql, toOql } from '../lib/oql/builder.js';
  import { patiently } from '../lib/oql/retry.js';
  import { draftFor, parseSearchState, searchHref } from '../lib/oql/url.js';
  import { searchTopics } from '../lib/oql/topics.js';
  import { countText } from '../lib/oql/total.js';
  import { tooltip } from '../lib/tooltip.js';
  import { issueStore } from '../state/issues.svelte.js';
  import { live, liveState } from '../state/live.svelte.js';
  import { nav, navigate, page } from '../state/nav.svelte.js';
  import { loadPeople, people } from '../state/people.svelte.js';
  import { loadProjects, projects } from '../state/projects.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { failToast } from '../state/issues.svelte.js';

  const PAGE = 50;

  const st = $derived(parseSearchState(nav.query));
  const openKey = $derived(st.issue);
  const me = $derived(session.user?.id ?? null);

  // ---- the query being edited, and the saved filter it came from
  let draft = $state(untrack(() => st.oql));

  /** The saved filter in the URL: null, 'loading', 'missing' or the filter. */
  let saved = $state.raw(null);
  $effect(() => {
    const id = st.filter;
    if (!id) return void (saved = null);
    untrack(() => (saved = saved?.id === id ? saved : 'loading'));
    const ctrl = new AbortController();
    getFilter(id, { signal: ctrl.signal })
      .then((f) => {
        saved = f;
      })
      .catch((e) => {
        if (e?.name !== 'AbortError') saved = 'missing';
      });
    return () => ctrl.abort();
  });
  const filter = $derived(saved && typeof saved === 'object' ? saved : null);
  const modified = $derived(!!filter && draft.trim() !== filter.oql.trim());

  // The editor follows the URL (Back, Forward, links) and the filter once it
  // loads; edits in between are yours until the next of those.
  const shown = $derived(JSON.stringify([st.oql, st.filter, filter?.id ?? null, filter?.oql ?? null]));
  $effect(() => {
    shown;
    const next = untrack(() => draftFor(st, filter));
    if (next !== null) untrack(() => (draft = next));
  });

  // ---- running: a saved filter as itself (it counts the run), else the OQL
  let rev = $state(0);
  const runKey = $derived(JSON.stringify({ oql: st.oql, filter: st.oql ? null : st.filter, rev }));

  let snap = $state.raw({ items: [], status: 'loading', error: null, loadingMore: false, hasMore: false, highlights: new Map(), outOfFilter: new Set() });
  let list = $state.raw(null);
  let waiting = $state(0);
  let changed = $state(false);
  let announce = $state('');
  const announcer = createAnnouncer({ set: (t) => (announce = t) });
  $effect(() => () => announcer.dispose());

  const userOf = (id) => people.users.find((u) => u.id === id) ?? null;

  $effect(() => {
    const { oql, filter: filterId } = JSON.parse(runKey);
    // Stop waiting out a 429 once this run is replaced.
    const ctrl = new AbortController();
    const fetchPage = (cursor, limit) => {
      const q = `limit=${limit}${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`;
      const url = filterId ? `/filters/${encodeURIComponent(filterId)}/issues?${q}` : `/search/issues?oql=${encodeURIComponent(oql)}&${q}`;
      return patiently(() => api.get(url, { signal: ctrl.signal }), { signal: ctrl.signal, onWait: (ms) => (waiting = ms) })
        .then((page) => {
          // The total comes with the first page only.
          if (!cursor) total = page.total ?? null;
          return page;
        })
        .finally(() => (waiting = 0));
    };
    const l = createIssueList({
      api,
      store: issueStore,
      path: '',
      filters: { ...emptyFilters(), order: 'query' },
      fetchPage,
      matches: () => null,
      // A rank change alone never changes what matches.
      onUnknown: ({ fields }) => {
        if (!fields?.length || fields.some((f) => f !== 'rank')) changed = true;
      },
      me: untrack(() => me),
      pageSize: PAGE,
      onChange: (s) => (snap = s),
      onActivity: ({ issue, actorId, kind, fields }) => {
        const u = userOf(actorId);
        const name = u ? u.display_name || u.username : 'Someone';
        announcer.say(kind === 'issue.deleted' ? `${name} deleted ${issue.key}` : `${name} changed ${fieldsPhrase(fields)} of ${issue.key}`, name);
      },
    });
    untrack(() => {
      list = l;
      changed = false;
      activeId = null;
    });
    l.load();
    return () => {
      ctrl.abort();
      l.destroy();
      untrack(() => {
        if (list === l) list = null;
      });
    };
  });

  // Live: changes in any project you can see. Rows update in place; other
  // changes may alter what matches, which we say rather than guess.
  $effect(() => {
    loadProjects();
    loadPeople();
  });
  const topics = $derived(searchTopics(snap.items, projects.items).join(','));
  $effect(() => {
    const l = list;
    if (!l || !topics) return;
    return live.subscribe(topics.split(','), (ev) => l.handle(ev));
  });

  function run(oql = draft, { replace = false } = {}) {
    const text = oql.trim();
    const asFilter = !!filter && text === filter.oql.trim();
    const next = asFilter ? '' : text;
    if (next === st.oql && !openKey) rev++;
    else navigate(searchHref({ oql: next, filter: st.filter, issue: null }, nav.query), { replace, scroll: false });
  }

  // ---- basic / advanced
  const basicValue = $derived(fromOql(draft));
  // Basic only when the builder can show the query faithfully.
  const mode = $derived(st.mode === 'basic' && basicValue ? 'basic' : 'advanced');
  let mismatch = $state(false);
  function setMode(mode) {
    if (mode === 'basic' && !basicValue && draft.trim()) return void (mismatch = true);
    mismatch = false;
    navigate(searchHref({ mode }, nav.query), { replace: true, scroll: false });
  }
  function onBasic(b) {
    draft = toOql(b);
    // Each chip is a small step: keep one history entry for the basic search.
    run(draft, { replace: true });
  }

  // ---- saving
  let dialog = $state({ open: false, filter: null });
  async function saveChanges() {
    if (!filter) return;
    try {
      saved = await saveFilter(filter.id, { oql: draft.trim() });
      toast.success(`Saved “${filter.name}”`);
      navigate(searchHref({ oql: '', filter: filter.id }, nav.query), { replace: true });
      rev++;
    } catch (e) {
      failToast(`“${filter.name}” wasn’t saved`, e);
    }
  }
  function onSaved(f) {
    saved = f;
    if (f.id !== st.filter) navigate(searchHref({ oql: '', filter: f.id, issue: null }, nav.query));
  }
  async function toggleStar() {
    const next = await setStar(filter, !filter.starred);
    if (next) saved = next;
  }
  async function removeFilter() {
    if (await deleteFilter(filter)) navigate(searchHref({ oql: draft.trim(), filter: null }, nav.query), { replace: true });
  }
  function leaveFilter() {
    navigate(searchHref({ oql: draft.trim(), filter: null }, nav.query));
  }

  // ---- results, panel, keyboard
  let activeId = $state(null);
  /** @type {any} */ let table = $state();
  /** @type {any} */ let editor = $state();
  // The table is shared with project lists; across projects it is read-only
  // (edit in the side panel, which knows each issue's project).
  const tableMeta = { canEdit: false, targets: () => [], user: userOf };

  function openIssue(key) {
    const found = snap.items.find((x) => x.key === key);
    if (found) activeId = found.id;
    navigate(searchHref({ issue: key }, nav.query), { scroll: false });
  }
  function closePanel() {
    navigate(searchHref({ issue: null }, nav.query), { scroll: false });
    tick().then(() => table?.focus());
  }
  $effect(() => {
    const key = openKey;
    const found = key && snap.items.find((x) => x.key === key);
    if (found && untrack(() => activeId) !== found.id) untrack(() => table?.cursorTo(found.id));
  });
  function step(delta) {
    const issue = table?.move(delta);
    if (issue && openKey) navigate(searchHref({ issue: issue.key }, nav.query), { replace: true, scroll: false });
    else table?.focus();
  }
  $effect(() => {
    const group = 'Search';
    return registerCommands([
      { id: 'list-next', title: 'Next issue', group, keys: ISSUE_KEYS.next, palette: false, run: () => step(1) },
      { id: 'list-prev', title: 'Previous issue', group, keys: ISSUE_KEYS.prev, palette: false, run: () => step(-1) },
      { id: 'list-open', title: 'Open the highlighted issue', group, keys: ISSUE_KEYS.open, palette: false, bind: false, run: () => {} },
      { id: 'list-close', title: 'Close the issue', group, keys: 'escape', palette: false, run: () => openKey && closePanel() },
      { id: 'search-edit', title: 'Edit the query', group, keys: ISSUE_KEYS.filter, icon: 'search', keywords: 'oql focus', run: () => editor?.focus() },
      { id: 'search-save', title: 'Save the query as a filter', group, icon: 'star', keywords: 'filter keep', run: () => (dialog = { open: true, filter: null }) },
    ]);
  });

  $effect(() => {
    page.title = filter ? filter.name : 'Search';
  });

  const problem = $derived(snap.status === 'invalid' ? (snap.error?.problem?.oql_error ?? null) : null);
  /** How many match, from the first page (null: not counted). */
  let total = $state.raw(null);
  const shownCount = $derived(countText(total, snap.items.length, snap.hasMore));
  const liveLabel = $derived({ live: 'Live: changes appear as they happen', connecting: 'Connecting for live updates…', reconnecting: 'Reconnecting… changes will catch up', revoked: 'Live updates stopped', idle: 'Live updates off' }[liveState.status]);
</script>

<div class="search-root" class:with-panel={!!openKey}>
  <div class="page page--wide search-page">
    <div class="visually-hidden" aria-live="polite" aria-atomic="true">{announce}</div>

    <header class="head">
      <div class="title">
        {#if filter}
          <button type="button" class="star" class:on={filter.starred} aria-pressed={filter.starred} aria-label={filter.starred ? `Unstar ${filter.name}` : `Star ${filter.name}`} onclick={toggleStar}>
            <Icon name={filter.starred ? 'star-filled' : 'star'} size={20} />
          </button>
          <div>
            <h1>{filter.name}</h1>
            <p class="sub">
              {sharedWith(filter)}{#if !filter.is_owner && filter.owner}, by {filter.owner.display_name || filter.owner.username}{/if}
              {#if modified}<span class="modified">Edited, not saved</span>{/if}
            </p>
          </div>
        {:else}
          <h1>Search</h1>
          {#if saved === 'missing'}<p class="sub warn-text">That filter no longer exists, or isn’t shared with you.</p>{/if}
        {/if}
      </div>
      <div class="head-actions">
        <div class="modes" role="radiogroup" aria-label="Search mode">
          <button type="button" role="radio" aria-checked={mode === 'basic'} onclick={() => setMode('basic')}>Basic</button>
          <button type="button" role="radio" aria-checked={mode === 'advanced'} onclick={() => setMode('advanced')}>Advanced</button>
        </div>
        <OqlHelp onpick={(oql) => ((draft = oql), run(oql))} />
      </div>
    </header>

    {#if mismatch}
      <div class="notice" role="status">
        <Icon name="info" size={16} />
        <p>This query uses more than the basic view can show, such as <code>OR</code>, <code>NOT</code> or comparisons. Keep editing it here, or clear it to start a basic search.</p>
        <Button size="sm" onclick={() => ((draft = ''), (mismatch = false), navigate(searchHref({ mode: 'basic', oql: '', filter: null }, nav.query)))}>Clear and switch</Button>
        <IconButton icon="x" size="sm" label="Dismiss" onclick={() => (mismatch = false)} />
      </div>
    {/if}

    <section class="query" aria-label="Query">
      {#if mode === 'basic'}
        <BasicBuilder value={basicValue} onchange={onBasic} onrun={() => run()} />
        {#if draft}<p class="as-oql"><span>OQL</span><code>{draft}</code></p>{/if}
      {:else}
        <OqlEditor bind:this={editor} bind:value={draft} label="Query" hideLabel oqlError={problem} onrun={run} autofocus={!st.oql && !st.filter}>
          {#snippet actions()}
            <Button size="sm" variant="primary" icon="search" onclick={() => run()} {@attach tooltip('Run the query', { shortcut: 'mod+enter' })}>Run</Button>
          {/snippet}
        </OqlEditor>
      {/if}

      <div class="save-row">
        {#if filter && filter.is_owner && modified}
          <Button size="sm" variant="secondary" icon="check" onclick={saveChanges}>Save changes to “{filter.name}”</Button>
        {/if}
        <Button size="sm" variant="ghost" icon="star" onclick={() => (dialog = { open: true, filter: null })}>{filter ? 'Save as new filter' : 'Save as filter'}</Button>
        {#if filter}
          {#if filter.is_owner}<Button size="sm" variant="ghost" icon="pencil" onclick={() => (dialog = { open: true, filter })}>Rename or share</Button>{/if}
          {#if filter.can_delete}<Button size="sm" variant="ghost" icon="trash" onclick={removeFilter}>Delete</Button>{/if}
          <Button size="sm" variant="ghost" icon="x" onclick={leaveFilter}>Close filter</Button>
        {/if}
        <a class="all-filters" href="/filters">All filters</a>
      </div>
    </section>

    <div class="meta-row">
      <span class="count" aria-live="polite">
        {#if snap.status === 'ready'}{shownCount}{:else if waiting}Busy, trying again in {Math.ceil(waiting / 1000)}s…{/if}
      </span>
      <span class="live {liveState.status}" class:hidden={snap.status !== 'ready'} role="img" aria-label={liveLabel} {@attach tooltip(liveLabel)}></span>
      {#if changed}
        <button type="button" class="changed" onclick={() => ((changed = false), list?.load())}><Icon name="refresh" size={14} />Issues changed that may match. Refresh</button>
      {/if}
      {#if snap.items.length}<span class="hint"><Kbd keys="j" subtle /><Kbd keys="k" subtle /> move, <Kbd keys="enter" subtle /> open</span>{/if}
    </div>

    {#if snap.status === 'loading'}
      <div class="panel loading" aria-busy="true" aria-label="Searching">
        {#each { length: 8 } as _, i (i)}
          <div class="sk-row"><Skeleton width="16px" height="16px" /><Skeleton width="60px" /><Skeleton width="{40 + ((i * 17) % 45)}%" /><Skeleton width="80px" height="20px" /></div>
        {/each}
      </div>
    {:else if snap.status === 'invalid'}
      <div class="panel">
        <EmptyState icon="search" title={st.filter && !st.oql ? 'This filter’s query no longer works' : 'Fix the query to see results'}>
          {#if problem}<Prose text={problem.message} capital />{#if problem.hint}. <Prose text={problem.hint} capital />{/if}{:else}{snap.error?.message}{/if}
        </EmptyState>
      </div>
    {:else if snap.status === 'error'}
      <div class="panel">
        <EmptyState icon="alert" title={snap.error?.status === 429 ? 'Search is busy right now' : 'The search didn’t run'}>
          {snap.error?.status === 429 ? 'Too many searches at once. Try again in a moment.' : snap.error?.message}
          {#snippet actions()}<Button icon="refresh" onclick={() => list?.load()}>Try again</Button>{/snippet}
        </EmptyState>
      </div>
    {:else if !snap.items.length}
      <div class="panel">
        <EmptyState icon="search" title="No issues match">
          {st.oql || st.filter ? 'Try fewer conditions, or look in more projects.' : 'There are no issues you can see yet.'}
        </EmptyState>
      </div>
    {:else}
      <IssueTable
        bind:this={table}
        bind:activeId
        items={snap.items}
        highlights={snap.highlights}
        outOfFilter={snap.outOfFilter}
        meta={tableMeta}
        {openKey}
        hasMore={snap.hasMore}
        loadingMore={snap.loadingMore}
        onloadmore={() => list?.loadMore()}
        onopen={openIssue}
        label="Search results"
        selectable={false}
      />
    {/if}
  </div>

  <IssuePanel issueKey={openKey} onclose={closePanel} />
</div>

<SaveFilterDialog bind:open={dialog.open} filter={dialog.filter} oql={draft.trim()} onsaved={onSaved} />

<style>
  @media (min-width: 1280px) {
    .search-root.with-panel .search-page {
      padding-right: calc(var(--panel-w) + var(--space-6));
    }
  }
  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
  }
  .title {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    min-width: 0;
  }
  h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
    line-height: var(--leading-tight);
    overflow-wrap: anywhere;
  }
  .sub {
    margin-top: var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-sm);
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .modified {
    color: var(--warn);
  }
  .warn-text {
    color: var(--warn);
  }
  .star {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    margin-top: 2px;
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
  .head-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .modes {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
  }
  .modes button {
    height: 28px;
    padding: 0 var(--space-3);
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .modes button[aria-checked='true'] {
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-1);
  }
  .notice {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--info-soft);
    font-size: var(--text-sm);
  }
  .notice p {
    flex: 1;
  }
  .notice code,
  .as-oql code {
    font-family: var(--font-mono);
  }
  .query {
    display: grid;
    gap: var(--space-2);
    margin-bottom: var(--space-5);
  }
  .as-oql {
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
    font-size: var(--text-xs);
    color: var(--text-muted);
    overflow-wrap: anywhere;
  }
  .as-oql span {
    flex: none;
    color: var(--text-faint);
  }
  .save-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
  }
  .all-filters {
    margin-left: auto;
    font-size: var(--text-sm);
  }
  .meta-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-height: 24px;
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
    margin-left: auto;
  }
  .changed {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    padding: 2px var(--space-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-full);
    background: var(--surface-2);
    color: var(--text);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .changed:hover {
    border-color: var(--accent);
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
  .live.hidden {
    visibility: hidden;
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
      flex-direction: column;
    }
    .all-filters {
      margin-left: 0;
    }
  }
</style>
