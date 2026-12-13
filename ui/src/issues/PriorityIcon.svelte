<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from '../components/Icon.svelte';
  import { priorityOf } from '../state/issues.svelte.js';

  /** A priority glyph whose colour carries urgency; the name is its label. */
  /** @type {{ priority: string, size?: number, labelled?: boolean }} */
  let { priority, size = 16, labelled = false } = $props();
  const p = $derived(priorityOf(priority));
</script>

<span class="prio {p.tone}" role="img" aria-label="{p.label} priority">
  <Icon name={p.icon} {size} />
  {#if labelled}<span class="name" aria-hidden="true">{p.label}</span>{/if}
</span>

<style>
  .prio {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    flex: none;
  }
  .name {
    color: var(--text);
  }
  .danger {
    color: var(--danger);
  }
  .warn {
    color: var(--copper);
  }
  .neutral {
    color: var(--text-muted);
  }
  .info {
    color: var(--info);
  }
</style>
