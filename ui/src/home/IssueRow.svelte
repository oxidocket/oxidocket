<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One issue as a link row on Home: type, key, summary (and status if asked).
  import Lozenge from '../components/Lozenge.svelte';
  import TypeIcon from '../issues/TypeIcon.svelte';

  /** @type {{ issue: any, status?: boolean }} */
  let { issue, status = false } = $props();
</script>

<a class="row" href="/issues/{encodeURIComponent(issue.key)}">
  <TypeIcon type={issue.type} size={15} />
  <span class="mono key">{issue.key}</span>
  <span class="summary">{issue.summary}</span>
  {#if status}<Lozenge category={issue.status.category} dotColor={issue.status.color}>{issue.status.name}</Lozenge>{/if}
</a>

<style>
  .row {
    display: grid;
    grid-template-columns: auto auto minmax(0, 1fr) auto;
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
  .key {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .summary {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
