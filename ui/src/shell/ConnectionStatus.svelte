<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A quiet notice in the top bar while offline or the server can't be
  // reached; failed saves offer Retry in their toast meanwhile.
  import Icon from '../components/Icon.svelte';
  import { tooltip } from '../lib/tooltip.js';
  import { connection, followConnection } from '../state/connection.svelte.js';

  $effect(() => followConnection());
  const label = $derived(!connection.online ? 'Offline' : connection.unreachable ? 'Can’t reach the server' : '');
</script>

<span class="status" role="status" aria-live="polite">
  {#if label}
    <span class="pill" {@attach tooltip('Changes won’t save until the connection is back. Failed saves can be retried from their message.')}>
      <Icon name="alert" size={14} /><span class="text">{label}</span>
    </span>
  {/if}
</span>

<style>
  .status {
    display: contents;
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    height: 26px;
    padding: 0 var(--space-2-5);
    border: 1px solid color-mix(in srgb, var(--warn) 45%, var(--border));
    border-radius: var(--radius-full);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    white-space: nowrap;
  }
  @media (max-width: 560px) {
    /* Icon only on phones; the words stay for screen readers. */
    .text {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
  }
</style>
