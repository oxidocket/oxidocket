<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Instance-wide notices above every signed-in page: the administrators'
  // announcement banner and the maintenance notice. Both update live when an
  // administrator changes the settings (`instance` topic on the event stream).
  import Icon from '../components/Icon.svelte';
  import InstanceBanner from '../components/InstanceBanner.svelte';
  import { instance, loadInstance } from '../state/instance.svelte.js';
  import { live } from '../state/live.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { formatDateTime, relativeTime } from '../lib/format.js';

  const DISMISSED = 'oxidocket.banner.dismissed';

  $effect(() => {
    loadInstance();
    return live.subscribe(['instance'], (ev) => {
      if (ev.kind === 'settings.updated' || ev.kind === 'resync') loadInstance({ force: true });
    });
  });

  // An expiring banner disappears on time, without waiting for an event.
  let now = $state(Date.now());
  $effect(() => {
    const at = Date.parse(instance.banner?.expires_at ?? '');
    if (Number.isNaN(at)) return;
    const t = setTimeout(() => (now = Date.now()), Math.min(Math.max(0, at - Date.now()) + 500, 2 ** 31 - 1));
    return () => clearTimeout(t);
  });

  // Dismissing hides this exact banner on this device; a changed message shows again.
  const keyOf = (b) => (b ? `${b.severity}|${b.expires_at ?? ''}|${b.message}` : '');
  const readDismissed = () => {
    try {
      return localStorage.getItem(DISMISSED) ?? '';
    } catch {
      return '';
    }
  };
  let dismissed = $state(readDismissed());
  function dismiss() {
    dismissed = keyOf(instance.banner);
    try {
      localStorage.setItem(DISMISSED, dismissed);
    } catch {
      /* storage blocked: hidden until reload */
    }
  }

  const banner = $derived.by(() => {
    const b = instance.banner;
    if (!b?.message) return null;
    if (b.expires_at && Date.parse(b.expires_at) <= now) return null;
    if (b.severity !== 'critical' && dismissed === keyOf(b)) return null;
    return b;
  });
  const m = $derived(instance.maintenance);
  const isAdmin = $derived(!!session.user?.is_admin);
</script>

{#if m?.enabled}
  <div class="maint" class:admin={isAdmin} role="status">
    <Icon name="wrench" size={16} />
    <p>
      {#if isAdmin}
        <strong>Maintenance mode is on.</strong> Only administrators can make changes.
        <a href="/admin/settings#maintenance">Manage maintenance</a>
      {:else}
        <strong>Maintenance in progress.</strong>
        {m.message || 'Changes are paused for now; you can keep reading.'}
        {#if m.expected_end_at}
          <span class="when" title={formatDateTime(m.expected_end_at)}>Expected back {relativeTime(m.expected_end_at)}.</span>
        {/if}
      {/if}
    </p>
  </div>
{/if}
{#if banner}
  <InstanceBanner {banner} ondismiss={banner.severity === 'critical' ? undefined : dismiss} />
{/if}

<style>
  /* Maintenance is a state of the system, not an announcement: a neutral strip
     with a copper hazard edge, so it never reads as another warning banner. */
  .maint {
    position: relative;
    display: flex;
    align-items: flex-start;
    gap: var(--space-2-5);
    padding: var(--space-2) var(--space-4) var(--space-2) var(--space-6);
    background: var(--surface-2);
    color: var(--text);
    border-bottom: 1px solid var(--border);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    line-height: 1.45;
  }
  .maint::before {
    content: '';
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    width: 6px;
    background: repeating-linear-gradient(-45deg, var(--copper) 0 5px, transparent 5px 10px);
  }
  .maint :global(.icon) {
    flex: none;
    margin-top: 2px;
    color: var(--copper);
  }
  .maint strong {
    font-weight: var(--weight-bold);
  }
  .maint a {
    color: var(--accent);
    font-weight: var(--weight-semibold);
    margin-left: var(--space-1);
  }
  .when {
    color: var(--text-muted);
  }
  @media (max-width: 900px) {
    .maint {
      padding-left: var(--space-4);
    }
  }
</style>
