<script>
  // "My work": open issues assigned to you, by status, most recently updated
  // first. One search; a status with many issues links to the rest.
  import Icon from '../components/Icon.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import IssueRow from './IssueRow.svelte';
  import { api } from '../lib/api.js';
  import { groupMyWork } from '../lib/home.js';
  import { patiently } from '../lib/oql/retry.js';
  import { searchHref } from '../lib/oql/url.js';
  import { countText } from '../lib/oql/total.js';
  import { quoteIfNeeded } from '../lib/oql/tokens.js';

  /** @type {{ canCreate: boolean, oncreate: () => void }} */
  let { canCreate, oncreate } = $props();

  const MINE = 'assignee = me() AND category != done';
  const PER_GROUP = 5;
  const LOAD = 100;

  let work = $state({ status: 'loading', items: [], total: null, hasMore: false, error: '' });
  const groups = $derived(groupMyWork(work.items));
  /** Exact counts per status when there are more issues than were loaded. */
  let counts = $state({});
  const statusOql = (g) => `assignee = me() AND status = ${quoteIfNeeded(g.name)}`;

  $effect(() => {
    const ctrl = new AbortController();
    patiently(() => api.get(`/search/issues?oql=${encodeURIComponent(`${MINE} ORDER BY updated DESC`)}&limit=${LOAD}`, { signal: ctrl.signal }), { signal: ctrl.signal })
      .then(async (page) => {
        work = { status: 'ready', items: page.items, total: page.total ?? null, hasMore: !!page.next_cursor, error: '' };
        if (!page.next_cursor) return;
        // More than we show: count each status (one small search each, in turn).
        for (const g of groupMyWork(page.items)) {
          if (ctrl.signal.aborted) return;
          const res = await api.get(`/search/issues?oql=${encodeURIComponent(statusOql(g))}&limit=1`, { signal: ctrl.signal }).catch(() => null);
          if (res?.total) counts[g.key] = res.total;
        }
      })
      .catch((e) => {
        if (e?.name !== 'AbortError') work = { ...work, status: 'error', error: e?.message ?? '' };
      });
    return () => ctrl.abort();
  });

  const groupHref = (g) => searchHref({ oql: `${statusOql(g)} ORDER BY updated DESC` });
  const groupCount = (g) => (!work.hasMore ? String(g.count) : counts[g.key] ? `${counts[g.key].count.toLocaleString('en-US')}${counts[g.key].exact ? '' : '+'}` : '');
</script>

<section class="mywork" aria-labelledby="mywork-title">
  <div class="head">
    <h2 id="mywork-title">My work</h2>
    {#if work.status === 'ready' && work.items.length}
      <span class="count">{countText(work.total, work.items.length, work.hasMore)} open</span>
      <a class="all" href={searchHref({ oql: `${MINE} ORDER BY updated DESC` })}>Open in search</a>
    {/if}
  </div>

  {#if work.status === 'loading'}
    <div class="panel body" aria-busy="true" aria-label="Loading your work"><Skeleton lines={5} /></div>
  {:else if work.status === 'error'}
    <div class="panel body empty"><Icon name="alert" size={18} /><p>Your work didn’t load. {work.error}</p></div>
  {:else if !groups.length}
    <div class="panel body empty">
      <Icon name="check-circle" size={20} />
      <div>
        <h3>Nothing assigned to you is open</h3>
        <p>Issues assigned to you appear here, by status. To pick something up, look at what nobody has taken yet{canCreate ? ', or create an issue' : ''}.</p>
        <p class="actions">
          <a href={searchHref({ oql: 'assignee IS EMPTY AND category != done ORDER BY priority DESC' })}>Unassigned open issues</a>
          {#if canCreate}<button type="button" class="link" onclick={oncreate}>Create an issue</button>{/if}
        </p>
      </div>
    </div>
  {:else}
    <div class="panel body">
      {#each groups as g (g.key)}
        <div class="group">
          <h3 class="group-head">
            <Lozenge category={g.category} dotColor={g.color}>{g.name}</Lozenge>
            <span class="n">{groupCount(g)}</span>
          </h3>
          <ul role="list">
            {#each g.issues.slice(0, PER_GROUP) as issue (issue.id)}<li><IssueRow {issue} /></li>{/each}
          </ul>
          {#if g.count > PER_GROUP || work.hasMore}
            <a class="more" href={groupHref(g)}>All {g.name.toLowerCase()} issues assigned to you</a>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</section>

<style>
  .head {
    display: flex;
    align-items: baseline;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .count {
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  .all {
    margin-left: auto;
    font-size: var(--text-sm);
  }
  .body {
    padding: var(--space-2) var(--space-3);
  }
  .group + .group {
    border-top: 1px solid var(--border);
    margin-top: var(--space-2);
    padding-top: var(--space-2);
  }
  .group-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-1);
    font-family: var(--font-sans);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .n {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .more {
    display: inline-block;
    margin: var(--space-1) var(--space-2) var(--space-2);
    font-size: var(--text-sm);
  }
  .empty {
    display: flex;
    gap: var(--space-3);
    align-items: flex-start;
    padding: var(--space-5);
    color: var(--text-muted);
  }
  .empty :global(.icon) {
    flex: none;
    color: var(--accent);
    margin-top: 2px;
  }
  .empty h3 {
    color: var(--text);
    font-size: var(--text-md);
    font-family: var(--font-sans);
    font-weight: var(--weight-semibold);
  }
  .empty p {
    margin-top: var(--space-1);
    font-size: var(--text-sm);
    max-width: 60ch;
  }
  .actions {
    display: flex;
    gap: var(--space-4);
    flex-wrap: wrap;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    cursor: pointer;
    text-decoration: underline;
    text-underline-offset: 3px;
  }
</style>
