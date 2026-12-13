<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // "My work": open issues assigned to you, by status, most recently updated
  // first. Every open status shows with its exact count (GET /search/facets);
  // one search fills the groups, and a status with nothing loaded yet gets
  // its own first few. A status with more links to the rest.
  import Icon from '../components/Icon.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import IssueRow from './IssueRow.svelte';
  import { api } from '../lib/api.js';
  import { myWorkGroups } from '../lib/home.js';
  import { patiently } from '../lib/oql/retry.js';
  import { searchHref } from '../lib/oql/url.js';
  import { countText } from '../lib/oql/total.js';
  import { quoteIfNeeded } from '../lib/oql/tokens.js';

  /** @type {{ canCreate: boolean, oncreate: () => void }} */
  let { canCreate, oncreate } = $props();

  const MINE = 'assignee = me() AND category != done';
  const PER_GROUP = 5;
  const LOAD = 100;

  let work = $state({ status: 'loading', facets: [], items: [], total: null, error: '' });
  /** Issues fetched for statuses the first page had none of: group key -> issues. */
  let extra = $state({});
  const statusOql = (g) => `assignee = me() AND status = ${quoteIfNeeded(g.name)}`;
  const groups = $derived(
    myWorkGroups(work.facets, work.items).map((g) => (g.issues.length || !extra[g.key] ? g : { ...g, issues: extra[g.key] })),
  );
  const shown = $derived(groups.reduce((n, g) => n + g.count, 0));

  $effect(() => {
    const ctrl = new AbortController();
    const get = (url) => patiently(() => api.get(url, { signal: ctrl.signal }), { signal: ctrl.signal });
    const q = encodeURIComponent(MINE);
    Promise.all([get(`/search/facets?by=status&oql=${q}`), get(`/search/issues?oql=${encodeURIComponent(`${MINE} ORDER BY updated DESC`)}&limit=${LOAD}`)])
      .then(async ([facets, page]) => {
        work = { status: 'ready', facets: facets.items, items: page.items, total: facets.total, error: '' };
        // Statuses beyond the first page: their own first few, in turn.
        for (const g of myWorkGroups(facets.items, page.items)) {
          if (ctrl.signal.aborted || g.issues.length) continue;
          const res = await get(`/search/issues?oql=${encodeURIComponent(`${statusOql(g)} ORDER BY updated DESC`)}&limit=${PER_GROUP}`).catch(() => null);
          if (res) extra[g.key] = res.items;
        }
      })
      .catch((e) => {
        if (e?.name !== 'AbortError') work = { ...work, status: 'error', error: e?.message ?? '' };
      });
    return () => ctrl.abort();
  });

  const groupHref = (g) => searchHref({ oql: `${statusOql(g)} ORDER BY updated DESC` });
</script>

<section class="mywork" aria-labelledby="mywork-title">
  <div class="head">
    <h2 id="mywork-title">My work</h2>
    {#if work.status === 'ready' && groups.length}
      <span class="count">{countText(work.total, work.items.length, false)} open</span>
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
            <span class="n">{g.count.toLocaleString('en-US')}</span>
          </h3>
          <ul role="list">
            {#each g.issues.slice(0, PER_GROUP) as issue (issue.id)}<li><IssueRow {issue} /></li>{/each}
          </ul>
          {#if g.count > Math.min(PER_GROUP, g.issues.length)}
            <a class="more" href={groupHref(g)}>All {g.name.toLowerCase()} issues assigned to you</a>
          {/if}
        </div>
      {/each}
      {#if work.total && shown < work.total.count}
        <a class="more" href={searchHref({ oql: `${MINE} ORDER BY updated DESC` })}>More in other statuses →</a>
      {/if}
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
