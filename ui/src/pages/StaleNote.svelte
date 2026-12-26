<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What is on the screen may be out of date, and asking again keeps failing.
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';

  /** @type {{ what: string, onretry: () => void }} */
  let { what, onretry } = $props();
</script>

<div class="stale" role="status">
  <Icon name="alert" size={16} />
  <span>{what} may be out of date: asking the server for the latest failed. It will be tried again.</span>
  <Button size="sm" icon="refresh" onclick={onretry}>Try now</Button>
</div>

<style>
  .stale {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    margin-bottom: var(--space-5);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    font-size: var(--text-sm);
  }
  span {
    flex: 1;
    min-width: 200px;
  }
</style>
