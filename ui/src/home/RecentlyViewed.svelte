<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Issues and pages you opened recently, on any device (kept on the server;
  // see GET /search/recent). What you lost access to drops out on its own.
  import Skeleton from '../components/Skeleton.svelte';
  import IssueRow from './IssueRow.svelte';
  import PageRow from './PageRow.svelte';
  import { loadViewed } from '../search/recent.js';

  let items = $state.raw(null);
  $effect(() => {
    const ctrl = new AbortController();
    loadViewed(8, { signal: ctrl.signal }).then(
      (viewed) => (items = viewed),
      (e) => e?.name !== 'AbortError' && (items = []),
    );
    return () => ctrl.abort();
  });
</script>

<section aria-labelledby="viewed-title">
  <h2 id="viewed-title">Recently viewed</h2>
  <div class="panel body">
    {#if items === null}
      <Skeleton lines={3} />
    {:else if !items.length}
      <p class="empty">Issues and pages you open show up here, on any device, so you can get back to them in a click.</p>
    {:else}
      <ul role="list">
        {#each items as { issue, page } ((issue ?? page).id)}
          <li>{#if page}<PageRow {page} />{:else}<IssueRow {issue} status />{/if}</li>
        {/each}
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
