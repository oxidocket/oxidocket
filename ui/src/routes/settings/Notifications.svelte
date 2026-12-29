<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Which notifications you get. Each switch saves at once.
  import Skeleton from '../../components/Skeleton.svelte';
  import { api } from '../../lib/api.js';
  import { failToast } from '../../state/issues.svelte.js';
  import { saved } from '../../state/toasts.svelte.js';
  import { writesPaused } from '../../state/instance.svelte.js';
  import { live } from '../../state/live.svelte.js';
  import { session } from '../../state/session.svelte.js';

  const OPTIONS = [
    { id: 'mentioned', label: 'Mentions', desc: 'Someone writes @your-username in an issue, a comment or a page.' },
    { id: 'assigned', label: 'Assignments', desc: 'Someone assigns an issue to you.' },
    { id: 'commented', label: 'Comments', desc: 'Someone comments on an issue you watch.' },
    { id: 'updated', label: 'Changes', desc: 'Someone changes an issue you watch: its status, priority, assignee, fields.' },
    { id: 'resolved', label: 'Resolved', desc: 'An issue you watch is moved to done.' },
  ];

  /** @type {Record<string, boolean>|null} */ let settings = $state(null);
  let saving = $state(false);

  $effect(() => {
    api
      .get('/notifications/settings')
      .then((s) => (settings = s))
      .catch((e) => failToast(`Couldn't load your notification settings`, e));
  });

  // Changes made in your other tabs (or by API clients) show up here.
  $effect(() => {
    const me = session.user?.id;
    if (!me) return;
    return live.subscribe([`user:${me}`], (ev) => {
      if (ev.kind === 'notification_settings.updated' && ev.data && !saving) settings = ev.data;
    });
  });

  async function set(id, on) {
    const before = settings;
    settings = { ...settings, [id]: on };
    saving = true;
    try {
      settings = await api.put('/notifications/settings', settings);
      saved(`${OPTIONS.find((o) => o.id === id)?.label ?? 'Notification'} notifications`, { verb: on ? 'turned on' : 'turned off' });
    } catch (e) {
      settings = before;
      failToast(`Couldn't save`, e);
    } finally {
      saving = false;
    }
  }
</script>

<section class="panel card" aria-labelledby="notif-title" aria-busy={!settings || saving}>
  <h2 id="notif-title">Notifications</h2>
  <p class="lede">
    They appear under the bell in the top bar, live. You watch the issues you report, are assigned or comment on; use Watch on any issue to follow it, or stop watching to hear only about mentions and
    assignments there. Nothing is sent by email.
  </p>
  {#if !settings}
    <Skeleton lines={5} />
  {:else}
    <ul class="options" role="list">
      {#each OPTIONS as o (o.id)}
        <li>
          <label class="option">
            <input type="checkbox" checked={settings[o.id]} disabled={writesPaused()} onchange={(e) => set(o.id, e.currentTarget.checked)} aria-describedby="notif-{o.id}" />
            <span class="text">
              <span class="name">{o.label}</span>
              <span class="desc" id="notif-{o.id}">{o.desc}</span>
            </span>
          </label>
        </li>
      {/each}
    </ul>
    <p class="always" id="notif-always">
      <strong>These always arrive.</strong> You cannot switch off the notifications that an administrator opened your personal project, or gave it to someone else while your account was not active.
    </p>
  {/if}
</section>

<style>
  .always {
    margin: var(--space-4) 0 0;
    max-width: 62ch;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .always strong {
    color: var(--text);
  }
  .lede {
    color: var(--text-muted);
    margin: var(--space-1) 0 var(--space-4);
    max-width: 68ch;
  }
  .options {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }
  .option {
    display: flex;
    align-items: flex-start;
    gap: var(--space-3);
    padding: var(--space-2-5) var(--space-2);
    border-radius: var(--radius-md);
    cursor: pointer;
  }
  .option:hover {
    background: var(--surface-2);
  }
  .option input {
    width: 16px;
    height: 16px;
    margin-top: 3px;
    accent-color: var(--accent-solid);
    flex: none;
  }
  .text {
    display: grid;
    gap: 2px;
  }
  .name {
    font-weight: var(--weight-medium);
  }
  .desc {
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
</style>
