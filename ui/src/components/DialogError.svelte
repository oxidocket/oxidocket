<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Why the action of a dialog failed, inside the dialog: a toast would sit
  // behind its backdrop. At the end of the body, and scrolled into view.
  import Icon from './Icon.svelte';

  /** @type {{ message?: string }} */
  let { message } = $props();
</script>

{#if message}
  <p class="failed" role="alert" {@attach (el) => el.scrollIntoView?.({ block: 'nearest' })}><Icon name="alert" size={16} /><span>{message}</span></p>
{/if}

<style>
  .failed {
    display: flex;
    gap: var(--space-2);
    margin: var(--space-4) 0 0;
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .failed :global(.icon) {
    flex: none;
    margin-top: 2px;
  }
</style>
