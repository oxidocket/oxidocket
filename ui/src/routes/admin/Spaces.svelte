<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Every personal space: whose it is, not what is in it or how it is shared.
  // Opening one takes a reason, and its owner is told. The space of someone
  // who left can be given to someone else.
  import Avatar from '../../components/Avatar.svelte';
  import Button from '../../components/Button.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import DialogError from '../../components/DialogError.svelte';
  import DocsLink from '../../components/DocsLink.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Icon from '../../components/Icon.svelte';
  import Input from '../../components/Input.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import Textarea from '../../components/Textarea.svelte';
  import PickButton from '../../issues/PickButton.svelte';
  import { api } from '../../lib/api.js';
  import { formatDate, formatDateTime, relativeTime } from '../../lib/format.js';
  import { submitOnModEnter } from '../../lib/forms.js';
  import { basePath } from '../../lib/pages/paths.js';
  import { timeLeft } from '../../spaces/words.js';
  import { instance } from '../../state/instance.svelte.js';
  import { errorText } from '../../state/issues.svelte.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { loadPeople, people } from '../../state/people.svelte.js';
  import { adoptSpace, loadSpaces } from '../../state/spaces.svelte.js';
  import { saved } from '../../state/toasts.svelte.js';
  import { fetchPage } from './lib/adminApi.js';
  import { apiParams, filtersHref, parseFilters } from './lib/filters.js';
  import { createPager, infinite } from './lib/pager.svelte.js';

  /** @type {{ query: Record<string,string> }} */
  let { query } = $props();

  const PATH = '/admin/spaces';
  const SCHEMA = { q: { type: 'text' } };
  /** So long an account has to be deactivated before its space can be given away. */
  const WAIT = 7 * 24 * 3_600_000;
  const filters = $derived(parseFilters(query, SCHEMA));
  const pager = createPager((cursor, signal) => fetchPage(PATH, apiParams(filters, SCHEMA), { cursor, signal, limit: 50 }));
  $effect(() => {
    filters.q;
    pager.reset();
  });
  // svelte-ignore state_referenced_locally (it starts with what the address says)
  let q = $state(filters.q ?? '');
  $effect(() => {
    const next = q.trim();
    if (next === (filters.q ?? '')) return;
    const timer = setTimeout(() => navigate(filtersHref(PATH, { q: next }, SCHEMA), { replace: true, scroll: false }), 250);
    return () => clearTimeout(timer);
  });

  const on = $derived(instance.personal_spaces_enabled !== false);
  const nameOf = (u) => u?.display_name || u?.username || '';
  const whose = (s) => (s?.owner ? `the personal project of ${nameOf(s.owner)}` : `the personal project ${s?.name}`);
  const freeFrom = (s) => new Date(Date.parse(s.owner_deactivated_at) + WAIT);

  // ---- Open one for an hour ----
  let opening = $state.raw(/** @type {any} */ (null));
  let reason = $state('');
  let reasonError = $state(/** @type {string[]} */ ([]));
  let error = $state('');
  let busy = $state(false);
  function ask(s) {
    reason = error = '';
    reasonError = [];
    opening = s;
  }
  async function open(e) {
    e.preventDefault();
    if (!reason.trim()) return void (reasonError = ['Write why you need to read it.']);
    busy = true;
    error = '';
    reasonError = [];
    try {
      const space = await api.post(`${PATH}/${opening.id}/access`, { reason: reason.trim() });
      adoptSpace(space);
      opening = null;
      navigate(basePath({ space: space.name }));
    } catch (err) {
      if (err?.status === 422) reasonError = err.fieldErrors?.reason ?? [err.message];
      else if (err?.problem?.type === 'space_open') {
        error = 'You can read this personal project already. Close this and choose “Go to project”.';
        pager.refresh();
      } else explain(err);
    } finally {
      busy = false;
    }
  }

  /** What the server's refusals mean here. */
  function explain(err) {
    const type = err?.problem?.type;
    if (err?.status === 404) error = 'This personal project is not there any more.';
    else if (type === 'personal_spaces_off') error = 'Personal projects are switched off. While they are, nobody can open one or give it away.';
    else if (type === 'owner_recently_active') error = 'The owner is active, or was within the last 7 days, so the project stays theirs. The 7 days start again each time the account is activated.';
    else error = errorText(err);
    if (type || err?.status === 404) pager.refresh();
  }

  // ---- Give one away ----
  let giving = $state.raw(/** @type {any} */ (null));
  let heir = $state(/** @type {string|null} */ (null));
  const chosen = $derived(people.users.find((u) => u.id === heir));
  const candidates = $derived(people.users.filter((u) => u.id !== giving?.owner?.id).map((u) => ({ id: u.id, label: nameOf(u), hint: u.username, user: u, keywords: `${u.username} ${u.email ?? ''}` })));
  function give(s) {
    heir = null;
    error = '';
    giving = s;
    loadPeople();
  }
  async function reassign() {
    busy = true;
    error = '';
    try {
      const next = await api.post(`${PATH}/${giving.id}/owner`, { user_id: heir });
      pager.update((s) => (s.id === next.id ? next : s));
      loadSpaces({ force: true });
      saved(next.name, { verb: `belongs to ${nameOf(next.owner)} now` });
      giving = null;
    } catch (err) {
      const why = err?.fieldErrors?.user_id?.[0];
      if (err?.status === 422 && /already/.test(why ?? '')) error = `${nameOf(chosen)} has a personal project already, and nobody can have two. Choose someone else.`;
      else if (err?.status === 422) error = `${nameOf(chosen)} has no active account. Choose someone else.`;
      else explain(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="adm-head">
  <div>
    <h2>Personal projects</h2>
    <p>Everyone can have one, for pages of their own. Here you see whose they are, not what is in them. <DocsLink path="personal-projects.md">About personal projects</DocsLink></p>
  </div>
  <Button href="/admin/settings#spaces" icon="settings">Setting</Button>
</div>

{#if !on}
  <div class="adm-note warn"><Icon name="info" size={16} /><span>Personal projects are switched off. Owners can still read theirs. Nobody can open one or give it away until you <a href="/admin/settings#spaces">switch them on</a>.</span></div>
{/if}

<div class="adm-filters" class:below={!on} role="search" aria-label="Find personal projects">
  <div class="grow"><Input type="search" leadingIcon="search" label="Find a personal project" hideLabel placeholder="Name of the project or its owner" bind:value={q} /></div>
</div>

{#if pager.state.status === 'loading'}
  <div class="adm-table-wrap" aria-hidden="true">{#each { length: 4 } as _}<div class="sk"><Skeleton circle height="28px" /><Skeleton width="30%" /><Skeleton width="20%" /></div>{/each}</div>
{:else if pager.state.status === 'error' && !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="alert" title="The personal projects didn’t load">
      {pager.state.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => pager.reset()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="page" title={filters.q ? 'No such personal project' : 'No personal projects yet'}>{filters.q ? 'No personal project and no owner has this in the name.' : 'They show up here as people create them.'}</EmptyState>
  </div>
{:else}
  <div class="adm-table-wrap">
    <table class="adm-table">
      <caption class="visually-hidden">Personal projects</caption>
      <thead>
        <tr>
          <th scope="col">Project</th>
          <th scope="col">Owner’s account</th>
          <th scope="col" class="hide-sm">Created</th>
          <th scope="col" class="actions"><span class="visually-hidden">Actions</span></th>
        </tr>
      </thead>
      <tbody>
        {#each pager.state.items as s (s.id)}
          <tr>
            <td>
              <div class="who">
                <Avatar user={s.owner} size={28} decorative />
                <div class="names">
                  <span class="name">{s.name}</span>
                  <span class="adm-sub">{s.owner ? nameOf(s.owner) : 'Nobody'}</span>
                </div>
              </div>
            </td>
            <td>
              {#if !s.owner}<Lozenge tone="danger">Deleted</Lozenge>
              {:else if s.owner_is_active}Active
              {:else}
                <Lozenge tone="warn">Deactivated</Lozenge>
                {#if s.owner_deactivated_at}<span class="adm-sub" title={formatDateTime(s.owner_deactivated_at)}>{relativeTime(s.owner_deactivated_at)}</span>{/if}
              {/if}
            </td>
            <td class="hide-sm nowrap" title={formatDateTime(s.created_at)}>{relativeTime(s.created_at)}</td>
            <td class="actions">
              <div class="acts">
                {#if on && !(s.owner && s.owner_is_active)}<Button size="sm" variant="ghost" onclick={() => give(s)} aria-label="Give away {whose(s)}">Give away…</Button>{/if}
                {#if s.my_role}
                  <Button size="sm" href={basePath({ space: s.name })} aria-label="Go to project {s.name}">Go to project</Button>
                {:else if on}
                  <Button size="sm" onclick={() => ask(s)} aria-label="Open {whose(s)}">Open…</Button>
                {/if}
              </div>
              {#if s.access_expires_at}<span class="adm-sub">{timeLeft(s.access_expires_at)}</span>{/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if pager.state.cursor}
    <div class="adm-more" {@attach infinite(() => pager.more())}>
      <Button loading={pager.state.status === 'more'} onclick={() => pager.more()}>Load more personal projects</Button>
    </div>
  {/if}
{/if}

<Dialog open={!!opening} onclose={() => (opening = null)} title="Open {whose(opening)}?" description="You can read everything in it for one hour, and change nothing.">
  <form id="open-space" class="form" onsubmit={open} {@attach submitOnModEnter} novalidate>
    <div class="adm-note warn">
      <Icon name="bell" size={16} />
      <span>{#if opening?.owner}<strong>{nameOf(opening.owner)} gets a notification</strong> with your name and this reason. It{:else}It{/if} is also recorded in the audit log.</span>
    </div>
    <Textarea label="Reason" bind:value={reason} error={reasonError} rows={3} maxlength={500} hint="At most 500 characters." data-autofocus />
  </form>
  <DialogError message={error} />
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (opening = null)}>Cancel</Button>
    <Button variant="primary" type="submit" form="open-space" loading={busy}>Open for an hour</Button>
  {/snippet}
</Dialog>

<Dialog open={!!giving} onclose={() => (giving = null)} title="Give away {whose(giving)}?">
  {#if giving}
    <div class="form">
      {#if giving.can_reassign}
        <p>The new owner gets the project with every page in it, and it stays shared as it was. {giving.owner ? `If ${nameOf(giving.owner)} comes back, they find a notification about it, and can create a new personal project.` : ''}</p>
        <div class="pick">
          <span id="heir-l">New owner</span>
          <PickButton variant="button" label={chosen ? `${nameOf(chosen)}, choose the new owner` : 'Choose a person as the new owner'} describedby="heir-l" items={candidates} value={heir} emptyText="Nobody found" width={320} onselect={(v) => ((heir = v), (error = ''))}>
            {#if chosen}<Avatar user={chosen} size={20} decorative />{nameOf(chosen)}{:else}<Icon name="user-plus" size={15} />Choose a person{/if}
          </PickButton>
        </div>
        <p class="muted">Someone without a personal project of their own.</p>
      {:else}
        <p>This is possible once the account has been deactivated for 7 days without a break, so that nobody loses a personal project by mistake.</p>
        {#if giving.owner_deactivated_at}<p>For this one, that is from <strong>{formatDate(freeFrom(giving))}</strong>, unless {nameOf(giving.owner)} is activated again before.</p>{/if}
      {/if}
    </div>
  {/if}
  <DialogError message={error} />
  {#snippet footer()}
    {#if giving?.can_reassign}
      <Button variant="ghost" onclick={() => (giving = null)}>Cancel</Button>
      <Button variant="primary" disabled={!heir} loading={busy} onclick={reassign}>Give it away</Button>
    {:else}
      <Button onclick={() => (giving = null)}>Close</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .who {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-width: 0;
  }
  .names {
    display: grid;
    min-width: 0;
  }
  .name {
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .form p {
    margin: 0;
  }
  .below {
    margin-top: var(--space-4);
  }
  .grow {
    max-width: 360px;
  }
  .pick {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .sk {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border-bottom: 1px solid var(--border);
  }
  @media (max-width: 700px) {
    .hide-sm {
      display: none;
    }
  }
</style>
