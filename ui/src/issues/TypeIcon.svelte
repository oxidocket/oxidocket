<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from '../components/Icon.svelte';
  import { safeColor } from '../lib/format.js';
  import { tooltip } from '../lib/tooltip.js';

  /** An issue type's icon in its colour, labelled with the type name. */
  /** @type {{ type: { id?: string, name: string, icon: string, color: string }, size?: number, tip?: boolean }} */
  let { type, size = 16, tip = true } = $props();
</script>

<span class="type" style:--c={safeColor(type?.color, type?.id)} role="img" aria-label={type?.name} {@attach tooltip(tip ? type?.name : '')}>
  <Icon name={type?.icon} fallback="ticket" {size} />
</span>

<style>
  .type {
    display: inline-grid;
    place-items: center;
    flex: none;
    color: var(--c);
  }
</style>
