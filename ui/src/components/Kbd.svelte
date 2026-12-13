<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { formatKeys, isMacPlatform } from '../lib/keymap.js';

  /** Render a binding like "mod+k" or "g p" as key caps. */
  /** @type {{ keys: string, subtle?: boolean }} */
  let { keys, subtle = false } = $props();
  const steps = $derived(formatKeys(keys, isMacPlatform()));
</script>

<span class="kbd" class:subtle>
  {#each steps as caps, i}
    {#if i > 0}<span class="then">then</span>{/if}
    {#each caps as cap}<kbd>{cap}</kbd>{/each}
  {/each}
</span>

<style>
  .kbd {
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }
  kbd {
    display: inline-grid;
    place-items: center;
    min-width: 20px;
    height: 20px;
    padding: 0 5px;
    border: 1px solid var(--border-strong);
    border-bottom-width: 2px;
    border-radius: var(--radius-xs);
    background: var(--surface-2);
    color: var(--text-muted);
    font-family: var(--font-sans);
    font-size: 11px;
    font-weight: var(--weight-semibold);
    line-height: 1;
  }
  .subtle kbd {
    border-bottom-width: 1px;
    background: transparent;
  }
  .then {
    font-size: var(--text-xs);
    color: var(--text-muted);
    margin: 0 2px;
  }
</style>
