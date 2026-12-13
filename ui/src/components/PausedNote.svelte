<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Next to a disabled save action while maintenance mode pauses writes for
  // this user (see state/instance.svelte.js `writesPaused`).
  import Icon from './Icon.svelte';
  import { writesPaused, WRITES_PAUSED } from '../state/instance.svelte.js';
</script>

{#if writesPaused()}
  <p class="paused" role="note"><Icon name="wrench" size={14} /> {WRITES_PAUSED}</p>
{/if}

<style>
  .paused {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0 auto 0 0;
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .paused :global(.icon) {
    flex: none;
    color: var(--copper);
  }
</style>
