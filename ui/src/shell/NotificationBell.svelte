<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The bell in the top bar: unread count (live), opens the inbox.
  import Icon from '../components/Icon.svelte';
  import { unreadText } from '../lib/notificationText.js';
  import { tooltip } from '../lib/tooltip.js';
  import { notifications, followNotifications } from '../state/notifications.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { nav } from '../state/nav.svelte.js';

  $effect(() => {
    const id = session.user?.id;
    if (!id) return;
    return followNotifications(id);
  });

  const count = $derived(notifications.unread);
  const shown = $derived(count > 99 ? '99+' : String(count));
  const label = $derived(count ? `Notifications, ${unreadText(count)}` : 'Notifications');

  // Tell screen-reader users when something new arrives (not on page load).
  // The text is cleared after a moment, so an identical later message is
  // announced again.
  let said = $state('');
  let seen = 0;
  let clear = null;
  $effect(() => {
    const n = notifications.arrived;
    if (n > seen) {
      said = `New notification.${count ? ` ${unreadText(count)}.` : ''}`;
      clearTimeout(clear);
      clear = setTimeout(() => (said = ''), 4000);
    }
    seen = n;
  });
  $effect(() => () => clearTimeout(clear));
</script>

<a
  class="bell"
  class:active={nav.route?.name === 'notifications'}
  href="/notifications"
  aria-label={label}
  aria-current={nav.route?.name === 'notifications' ? 'page' : undefined}
  {@attach tooltip(label, { placement: 'bottom', shortcut: 'g n' })}
>
  <Icon name="bell" size={18} />
  {#if count}<span class="badge" aria-hidden="true">{shown}</span>{/if}
</a>
<span class="visually-hidden" aria-live="polite">{said}</span>

<style>
  .bell {
    position: relative;
    display: inline-grid;
    place-items: center;
    width: var(--control-md);
    height: var(--control-md);
    color: var(--text-muted);
    border-radius: var(--radius-sm);
    transition: background-color var(--dur-1) var(--ease-out);
  }
  .bell:hover,
  .bell.active {
    background: var(--surface-2);
    color: var(--text);
  }
  .badge {
    position: absolute;
    top: 2px;
    right: 1px;
    min-width: 16px;
    height: 16px;
    padding: 0 4px;
    border-radius: var(--radius-full);
    background: var(--accent-solid);
    color: var(--on-accent);
    font-size: 10px;
    font-weight: var(--weight-semibold);
    line-height: 16px;
    text-align: center;
    box-shadow: 0 0 0 2px var(--bg);
    font-variant-numeric: tabular-nums;
  }
</style>
