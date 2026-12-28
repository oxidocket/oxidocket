<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Who gets notified about the issue. Anyone who can see it may watch;
  // members may add other people.
  import Avatar from '../../components/Avatar.svelte';
  import PickButton from '../PickButton.svelte';
  import { api } from '../../lib/api.js';
  import { tooltip } from '../../lib/tooltip.js';
  import { session } from '../../state/session.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { issuePaths } from '../../lib/prefetch.js';
  import { errorText, fetchSection, failToast } from '../../state/issues.svelte.js';

  /** @type {{ issue: any, meta: any, rev?: number }} */
  let { issue, meta, rev = 0 } = $props();

  let watchers = $state.raw([]);
  let busy = $state(false);
  const path = $derived(issuePaths(issue.key).watchers);
  const watching = $derived(watchers.some((w) => w.id === session.user?.id));
  const MAX_SHOWN = 6;
  // What the toggle means for your notifications (mentions and assignments arrive either way).
  const watchHelp = $derived(
    watching
      ? 'You get notified about comments, changes and when it’s done. Stop watching to hear only about mentions and assignments.'
      : 'Watch to get notified about comments, changes and when it’s done. Mentions and assignments reach you either way.',
  );

  $effect(() => {
    rev;
    const ctrl = new AbortController();
    fetchSection(path, { signal: ctrl.signal }).then((w) => (watchers = w)).catch(() => {});
    return () => ctrl.abort();
  });

  async function toggle() {
    busy = true;
    const me = session.user;
    const before = watchers;
    const at = path;
    watchers = watching ? watchers.filter((w) => w.id !== me.id) : [...watchers, me];
    try {
      if (before.some((w) => w.id === me.id)) await api.delete(`${at}/${me.id}`);
      else await api.post(at, {});
    } catch (e) {
      if (at === path) watchers = before;
      failToast(`Couldn't change watching`, e);
    } finally {
      busy = false;
    }
  }

  async function add(userId) {
    if (!userId || watchers.some((w) => w.id === userId)) return;
    try {
      watchers = await api.post(path, { user_id: userId }).then(() => api.get(path));
    } catch (e) {
      failToast(`Couldn't add the watcher`, e);
    }
  }

  const candidates = $derived(
    meta.members
      .map((m) => m.user)
      .filter((u) => !watchers.some((w) => w.id === u.id))
      .map((u) => ({ id: u.id, label: u.display_name || u.username, user: u, hint: u.username })),
  );
</script>

<div class="watchers">
  {#if watchers.length}
    <span class="stack" role="list" aria-label="{watchers.length} watching">
      {#each watchers.slice(0, MAX_SHOWN) as w (w.id)}
        <span role="listitem" {@attach tooltip(w.display_name || w.username)}><Avatar user={w} size={22} /></span>
      {/each}
      {#if watchers.length > MAX_SHOWN}<span class="more" role="listitem">+{watchers.length - MAX_SHOWN}</span>{/if}
    </span>
  {/if}
  <button
    type="button"
    class="toggle"
    class:on={watching}
    aria-pressed={watching}
    aria-describedby="watch-help-{issue.id}"
    disabled={busy}
    onclick={toggle}
    {@attach tooltip(watchHelp)}
  >
    {watching ? 'Watching' : 'Watch'}
  </button>
  <span class="visually-hidden" id="watch-help-{issue.id}">{watchHelp}</span>
  {#if meta.canEdit && candidates.length}
    <PickButton variant="cell" label="Add a watcher" items={candidates} onselect={add}>
      <span class="add">Add</span>
    </PickButton>
  {/if}
</div>

<style>
  .watchers {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .stack {
    display: inline-flex;
  }
  .stack > :global(span + span) {
    margin-left: -6px;
  }
  .stack :global(.avatar) {
    box-shadow: 0 0 0 2px var(--surface);
  }
  .more {
    display: grid;
    place-items: center;
    min-width: 22px;
    height: 22px;
    padding: 0 4px;
    border-radius: var(--radius-full);
    background: var(--surface-3);
    font-size: 11px;
    color: var(--text-muted);
  }
  .toggle {
    height: 24px;
    padding: 0 var(--space-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-full);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    cursor: pointer;
  }
  .toggle.on {
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .add {
    font-size: var(--text-sm);
    color: var(--accent);
  }
</style>
