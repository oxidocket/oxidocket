<script>
  // Says why write actions are disabled during maintenance. Placeholder for
  // the admin team's PausedNote (see state/writes.svelte.js): swap the body
  // for `<AdminPausedNote />` once it is on develop.
  import Icon from '../components/Icon.svelte';
  import { writesPaused } from '../state/writes.svelte.js';
</script>

{#if writesPaused()}
  <p class="paused" role="status"><Icon name="clock" size={14} />Changes are paused while OxiDocket is being maintained. You can keep reading.</p>
{/if}

<style>
  .paused {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
</style>
