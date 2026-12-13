<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Issues you opened recently, on any device (kept on the server; see
  // GET /search/recent). Issues you lost access to drop out on their own.
  import Skeleton from '../components/Skeleton.svelte';
  import IssueRow from './IssueRow.svelte';
  import { api } from '../lib/api.js';

  let items = $state.raw(null);
  $effect(() => {
    const ctrl = new AbortController();
    api.get('/search/recent?limit=8', { signal: ctrl.signal }).then(
      (res) => (items = res.items),
      (e) => e?.name !== 'AbortError' && (items = []),
    );
    return () => ctrl.abort();
  });
</script>

<section aria-labelledby="recent-issues-title">
  <h2 id="recent-issues-title">Recently viewed</h2>
  <div class="panel body">
    {#if items === null}
      <Skeleton lines={3} />
    {:else if !items.length}
      <p class="empty">Issues you open show up here, on any device, so you can get back to them in a click.</p>
    {:else}
      <ul role="list">
        {#each items as issue (issue.id)}<li><IssueRow {issue} status /></li>{/each}
      </ul>
    {/if}
  </div>
</section>

<style>
  h2 {
    margin-bottom: var(--space-3);
  }
  .body {
    padding: var(--space-2);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .empty {
    padding: var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
</style>
