<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Your starred filters with how many issues each matches now. Counting
  // runs the query (not the filter endpoint, so Home doesn't inflate its run
  // count), one at a time to stay well inside the search allowance.
  import Icon from '../components/Icon.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { api } from '../lib/api.js';
  import { patiently } from '../lib/oql/retry.js';
  import { filterHref } from '../search/filters.js';

  const SHOW = 8;
  let filters = $state.raw(null);
  /** filter id -> { count, exact } | 'invalid' | 'error' */
  let counts = $state({});

  $effect(() => {
    const ctrl = new AbortController();
    (async () => {
      try {
        const page = await api.get(`/filters?scope=starred&limit=${SHOW}`, { signal: ctrl.signal });
        filters = page.items;
        for (const f of page.items) {
          if (ctrl.signal.aborted) return;
          if (!f.validation.valid) {
            counts[f.id] = 'invalid';
            continue;
          }
          try {
            const res = await patiently(() => api.get(`/search/issues?oql=${encodeURIComponent(f.oql)}&limit=1`, { signal: ctrl.signal }), { signal: ctrl.signal });
            counts[f.id] = res.total ?? 'error';
          } catch {
            counts[f.id] = 'error';
          }
        }
      } catch (e) {
        if (e?.name !== 'AbortError') filters = [];
      }
    })();
    return () => ctrl.abort();
  });

  const fmt = (c) => (typeof c === 'object' ? `${c.count.toLocaleString('en-US')}${c.exact ? '' : '+'}` : '');
</script>

<section aria-labelledby="starred-title">
  <div class="head">
    <h2 id="starred-title">Starred filters</h2>
    <a href="/filters">All filters</a>
  </div>
  <div class="panel body">
    {#if filters === null}
      <Skeleton lines={3} />
    {:else if !filters.length}
      <p class="empty">Star a filter to keep it here with a live count, like “my team’s open bugs”. <a href="/filters/shared">Browse shared filters</a> or <a href="/search">write a search</a>.</p>
    {:else}
      <ul role="list">
        {#each filters as f (f.id)}
          {@const c = counts[f.id]}
          <li>
            <a class="row" href={filterHref(f)}>
              <Icon name="star-filled" size={14} />
              <span class="name">{f.name}</span>
              {#if c === 'invalid'}<span class="bad" title={f.validation.error?.message}>Doesn’t run</span>
              {:else if c && c !== 'error'}<span class="n" aria-label="{fmt(c)} issues">{fmt(c)}</span>
              {:else if c === undefined}<span class="n pending" aria-hidden="true">…</span>{/if}
            </a>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</section>

<style>
  .head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    margin-bottom: var(--space-3);
  }
  .head a {
    font-size: var(--text-sm);
  }
  .body {
    padding: var(--space-2);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-2);
    min-height: 36px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-sm);
    color: var(--text);
    text-decoration: none;
  }
  .row:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .row :global(.icon) {
    color: var(--warn);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .n {
    min-width: 2.5em;
    padding: 1px var(--space-2);
    border-radius: var(--radius-full);
    background: var(--surface-3);
    color: var(--text);
    font-size: var(--text-xs);
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .pending {
    color: var(--text-faint);
    background: none;
  }
  .bad {
    color: var(--danger);
    font-size: var(--text-xs);
  }
  .empty {
    padding: var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
</style>
