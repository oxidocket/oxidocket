<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Every signed-in browser session across all users, newest first, with
  // revoke. `?user=<id>` narrows to one person.
  import Button from '../../components/Button.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import Avatar from '../../components/Avatar.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Icon from '../../components/Icon.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import { api } from '../../lib/api.js';
  import { describeAgent, formatDateTime, relativeTime } from '../../lib/format.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { apiParams, filtersHref, parseFilters } from './lib/filters.js';
  import { fetchPage } from './lib/adminApi.js';
  import { createPager, infinite } from './lib/pager.svelte.js';
  import { formatCount } from './lib/text.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const PATH = '/admin/sessions';
  const SCHEMA = { user: { type: 'text', api: (v) => ['user_id', v] } };
  const filters = $derived(parseFilters(query, SCHEMA));
  const pager = createPager((cursor, signal) => fetchPage('/admin/sessions', apiParams(filters, SCHEMA), { cursor, signal, limit: 50 }));
  $effect(() => {
    filters.user;
    pager.reset();
  });
  const person = $derived(filters.user ? pager.state.items[0]?.user : null);

  let target = $state(null);
  let revoking = $state(false);
  async function revoke() {
    revoking = true;
    try {
      await api.delete(`/admin/sessions/${encodeURIComponent(target.id)}`);
      pager.remove((s) => s.id === target.id);
      toast.success(`Signed ${target.user.display_name || target.user.username} out of that session`);
      target = null;
    } catch (e) {
      toast.error(e.status === 404 ? 'That session had already ended.' : e.message);
      if (e.status === 404) pager.remove((s) => s.id === target.id);
      target = null;
    } finally {
      revoking = false;
    }
  }
  const device = (s) => {
    const a = describeAgent(s.user_agent ?? '');
    return { ...a, text: `${a.browser}${a.os ? ` on ${a.os}` : ''}` };
  };
</script>

<div class="adm-head">
  <div>
    <h2>Sessions</h2>
    <p>Browsers signed in right now, across everyone. Sign one out if a device is lost or you don't recognise it. To sign someone out everywhere, open them in Users.</p>
  </div>
</div>

{#if filters.user}
  <div class="scope">
    <Icon name="user" size={15} />
    <span>Showing sessions of <strong>{person ? person.display_name || person.username : 'one user'}</strong></span>
    <Button size="sm" variant="ghost" icon="x" onclick={() => navigate(PATH, { replace: true })}>Show everyone</Button>
  </div>
{/if}

{#if pager.state.status === 'loading'}
  <div class="adm-table-wrap" aria-hidden="true">{#each { length: 4 } as _}<div class="sk"><Skeleton circle height="28px" /><Skeleton width="30%" /><Skeleton width="20%" /></div>{/each}</div>
{:else if pager.state.status === 'error' && !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="alert" title="Sessions didn't load">
      {pager.state.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => pager.reset()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !pager.state.items.length}
  <div class="panel"><EmptyState icon="laptop" title="Nobody is signed in">{filters.user ? 'This person has no active sessions.' : 'Sessions appear here as people sign in.'}</EmptyState></div>
{:else}
  <div class="adm-meta"><span>{pager.state.total != null ? `${formatCount(pager.state.total)} active ${pager.state.total === 1 ? 'session' : 'sessions'}` : ''}</span></div>
  <div class="adm-table-wrap">
    <table class="adm-table">
      <caption class="visually-hidden">Active sessions</caption>
      <thead>
        <tr>
          <th scope="col">Person</th>
          <th scope="col">Device</th>
          <th scope="col" class="hide-sm">Last active</th>
          <th scope="col" class="hide-md">Signed in</th>
          <th scope="col" class="hide-md">Expires</th>
          <th scope="col" class="actions"><span class="visually-hidden">Actions</span></th>
        </tr>
      </thead>
      <tbody>
        {#each pager.state.items as s (s.id)}
          {@const d = device(s)}
          <tr>
            <td>
              <div class="who">
                <Avatar user={s.user} size={26} decorative />
                <div>
                  <a class="adm-rowlink" href="/admin/users?user={encodeURIComponent(s.user.id)}">{s.user.display_name || s.user.username}</a>
                  {#if !filters.user}<a class="adm-sub only" href={filtersHref(PATH, { user: s.user.id }, SCHEMA)}>Only their sessions</a>{/if}
                </div>
              </div>
            </td>
            <td>
              <span class="device"><Icon name={d.mobile ? 'phone' : d.browser === 'API client' ? 'api' : 'laptop'} size={15} />{d.text}</span>
              {#if s.current}<Lozenge tone="accent">This browser</Lozenge>{/if}
              {#if s.ip}<span class="adm-sub mono">{s.ip}</span>{/if}
            </td>
            <td class="hide-sm nowrap" title={formatDateTime(s.last_seen_at)}>{relativeTime(s.last_seen_at)}</td>
            <td class="hide-md nowrap" title={formatDateTime(s.created_at)}>{relativeTime(s.created_at)}</td>
            <td class="hide-md nowrap" title={formatDateTime(s.expires_at)}>{relativeTime(s.expires_at)}</td>
            <td class="actions">
              <Button size="sm" variant="ghost" onclick={() => (target = s)} aria-label="Sign {s.user.display_name || s.user.username} out of {d.text}">Sign out</Button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if pager.state.cursor}
    <div class="adm-more" {@attach infinite(() => pager.more())}>
      <Button loading={pager.state.status === 'more'} onclick={() => pager.more()}>Load more sessions</Button>
    </div>
  {/if}
{/if}

<Dialog open={!!target} onclose={() => (target = null)} size="sm" title={target?.current ? 'Sign out this browser?' : 'Sign out this session?'}>
  {#if target}
    <p class="muted">
      {#if target.current}
        This is the session you're using now, so you'll be signed out straight away.
      {:else}
        {target.user.display_name || target.user.username} will be signed out of {device(target).text}. They can sign in again unless their account is deactivated.
      {/if}
    </p>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (target = null)}>Cancel</Button>
    <Button variant="danger" loading={revoking} onclick={revoke}>Sign out</Button>
  {/snippet}
</Dialog>

<style>
  .scope {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
    padding: var(--space-1-5) var(--space-1-5) var(--space-1-5) var(--space-3);
    width: fit-content;
    border-radius: var(--radius-full);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
  }
  /* Revealed on the row the pointer or focus is on, to keep the table calm. */
  .only {
    color: var(--text-muted);
    opacity: 0;
    transition: opacity var(--dur-1) var(--ease-out);
  }
  tr:hover .only,
  tr:focus-within .only {
    opacity: 1;
  }
  @media (hover: none) {
    .only {
      opacity: 1;
    }
  }
  .device {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-right: var(--space-1-5);
  }
  .sk {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border-bottom: 1px solid var(--border);
  }
  @media (max-width: 1100px) {
    .hide-md {
      display: none;
    }
  }
  @media (max-width: 640px) {
    .hide-sm {
      display: none;
    }
  }
</style>
