<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // An administrator reads a space for an hour: say so, and for how long.
  import Icon from '../components/Icon.svelte';
  import { serverNow } from '../lib/clock.js';
  import { formatDateTime } from '../lib/format.js';
  import { timeLeft } from './words.js';

  /** @type {{ space: any, onover: () => void }} */
  let { space, onover } = $props();
  const owner = $derived(space.owner?.display_name || space.owner?.username);
  let now = $state(serverNow());
  /** The end we have asked about already. */
  let asked = 0;
  $effect(() => {
    const end = Date.parse(space.access_expires_at);
    // Still open when it should be over: our idea of the time is wrong, so do
    // not ask again and again.
    const wait = asked === end ? 30_000 : Math.max(0, end - serverNow()) + 500;
    const tick = setInterval(() => (now = serverNow()), 5000);
    const over = setTimeout(() => ((asked = end), onover()), wait);
    return () => (clearInterval(tick), clearTimeout(over));
  });
</script>

<aside class="opened" aria-label="Opened as an administrator">
  <Icon name="eye" size={16} />
  <p>You opened this personal project as an administrator{owner ? `, and ${owner} was told` : ''}. You can read it, not change it.</p>
  <time datetime={space.access_expires_at} title={formatDateTime(space.access_expires_at)}>{timeLeft(space.access_expires_at, now)}</time>
</aside>

<style>
  .opened {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-2-5);
    margin-bottom: var(--space-6);
    padding: var(--space-2-5) var(--space-4);
    border: 1px solid color-mix(in srgb, var(--warn) 35%, transparent);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .opened :global(.icon) {
    flex: none;
    translate: 0 3px;
  }
  p {
    flex: 1 1 240px;
    margin: 0;
  }
  time {
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
</style>
