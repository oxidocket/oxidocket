<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A report card: title and subtitle, a legend (two or more series; the
  // key mirrors the mark), and a chart / table switch so every value is
  // readable without hovering. Earlier data stays dimmed while reloading.
  import EmptyState from '../../components/EmptyState.svelte';
  import Skeleton from '../../components/Skeleton.svelte';

  /**
   * @type {{ title: string, subtitle?: string, legend?: Array<{ name: string, color?: string, kind: 'line'|'box'|'reference' }>,
   *          status: 'loading'|'ready'|'empty'|'error', reloading?: boolean, emptyText?: string, errorText?: string,
   *          chart: import('svelte').Snippet, table: import('svelte').Snippet, controls?: import('svelte').Snippet }}
   */
  let { title, subtitle, legend = [], status, reloading = false, emptyText = 'No data yet.', errorText = '', chart, table, controls } = $props();

  let asTable = $state(false);
  const id = `chart-${Math.random().toString(36).slice(2, 8)}`;
</script>

<section class="card" aria-labelledby={id}>
  <header>
    <div class="titles">
      <h2 {id}>{title}</h2>
      {#if subtitle}<p class="sub">{subtitle}</p>{/if}
    </div>
    {#if controls}<div class="controls">{@render controls()}</div>{/if}
    <div class="view" role="radiogroup" aria-label="{title}: show as">
      <button type="button" role="radio" aria-checked={!asTable} onclick={() => (asTable = false)}>Chart</button>
      <button type="button" role="radio" aria-checked={asTable} onclick={() => (asTable = true)}>Table</button>
    </div>
  </header>
  {#if status === 'ready' && legend.length > 1 && !asTable}
    <ul class="legend" aria-label="Legend">
      {#each legend as l, i (i)}
        <li><span class="key {l.kind}" style:background={l.kind === 'reference' ? undefined : l.color}></span>{l.name}</li>
      {/each}
    </ul>
  {/if}
  <div class="body" class:reloading>
    {#if status === 'loading'}
      <Skeleton height="220px" radius="8px" />
    {:else if status === 'error'}
      <EmptyState compact icon="alert" title="This report didn't load">{errorText}</EmptyState>
    {:else if status === 'empty'}
      <EmptyState compact icon="chart" title="Nothing to show yet">{emptyText}</EmptyState>
    {:else if asTable}
      <div class="table-wrap">{@render table()}</div>
    {:else}
      {@render chart()}
    {/if}
  </div>
</section>

<style>
  .card {
    padding: var(--space-4) var(--space-5) var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
    min-width: 0;
  }
  header {
    display: flex;
    align-items: flex-start;
    flex-wrap: wrap;
    gap: var(--space-3);
    margin-bottom: var(--space-2);
  }
  .titles {
    flex: 1;
    min-width: 200px;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }
  .sub {
    margin: 2px 0 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .controls {
    display: flex;
    gap: var(--space-2);
  }
  .view {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
  }
  .view button {
    padding: 2px 10px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .view button[aria-checked='true'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-4);
    margin: 0 0 var(--space-2);
    padding: 0;
    list-style: none;
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .legend li {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .key.box {
    width: 10px;
    height: 10px;
    border-radius: 2px;
  }
  .key.line,
  .key.reference {
    width: 14px;
    height: 2px;
    border-radius: 1px;
  }
  .key.reference {
    background: var(--text-muted);
    opacity: 0.7;
  }
  .body {
    transition: opacity var(--dur-2) var(--ease-out);
  }
  .body.reloading {
    opacity: 0.55;
  }
  .table-wrap {
    max-height: 320px;
    overflow: auto;
  }
</style>
