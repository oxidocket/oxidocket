<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One page as a link row on Home, beside IssueRow: its title and where it is.
  import Icon from '../components/Icon.svelte';
  import { placeOf, titleOf } from '../pages/cards.js';

  /** @type {{ page: import('../pages/cards.js').PageCard }} */
  let { page } = $props();
</script>

<a class="row" href={page.path}>
  <Icon name="page" size={15} />
  <span class="title" dir="auto">{titleOf(page)}</span>
  <span class="place">{placeOf(page)}</span>
</a>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 36px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    text-decoration: none;
  }
  .row:hover {
    background: var(--surface-2);
  }
  .row :global(.icon) {
    flex: none;
  }
  .title,
  .place {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* The title gives way last. */
  .title {
    flex: 0 1 auto;
    max-width: 75%;
    color: var(--text);
  }
  .place {
    flex: 1 1 0;
    font-size: var(--text-xs);
    text-align: right;
  }
</style>
