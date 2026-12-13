<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The table view of a chart: every value, no hovering needed.
  /** @type {{ caption: string, columns: string[], rows: Array<Array<string|number>> }} */
  let { caption, columns, rows } = $props();
</script>

<table>
  <caption class="visually-hidden">{caption}</caption>
  <thead>
    <tr>{#each columns as c, i (i)}<th scope="col" class:num={i > 0}>{c}</th>{/each}</tr>
  </thead>
  <tbody>
    {#each rows as r, i (i)}
      <tr>{#each r as v, j (j)}{#if j === 0}<th scope="row">{v}</th>{:else}<td class="num">{v}</td>{/if}{/each}</tr>
    {/each}
  </tbody>
</table>

<style>
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: 6px 10px;
    border-bottom: 1px solid var(--border);
    text-align: left;
    white-space: nowrap;
  }
  thead th {
    position: sticky;
    top: 0;
    background: var(--surface);
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
  tbody th {
    font-weight: var(--weight-regular);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
</style>
