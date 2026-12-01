<script>
  // Users: search, filter and page through accounts; a drawer (?user=<id>)
  // holds everything you can do to one account.
  import { untrack } from 'svelte';
  import Button from '../../components/Button.svelte';
  import Input from '../../components/Input.svelte';
  import Select from '../../components/Select.svelte';
  import Avatar from '../../components/Avatar.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import UserDrawer from './parts/UserDrawer.svelte';
  import CreateUserDialog from './parts/CreateUserDialog.svelte';
  import { navigate } from '../../state/nav.svelte.js';
  import { formatDate, formatDateTime, relativeTime } from '../../lib/format.js';
  import { apiParams, filtersHref, isFiltered, parseFilters } from './lib/filters.js';
  import { fetchPage } from './lib/adminApi.js';
  import { createPager, infinite } from './lib/pager.svelte.js';
  import { SOURCE_LABELS } from './lib/users.js';
  import { plural } from './lib/text.js';
  import Icon from '../../components/Icon.svelte';

  /** @type {{ query: Record<string,string>, features: { identities: boolean, userFilters: boolean } }} */
  let { query, features } = $props();

  const PATH = '/admin/users';
  const PAGE = 50;
  const FILL_PAGES = 10;

  // Role and sign-in filter on the server when it supports them (with a
  // total); on older servers they apply to the rows loaded so far.
  const server = $derived(!!features.userFilters);
  const SCHEMA = $derived({
    q: { type: 'text' },
    status: { type: 'enum', values: ['all', 'active', 'inactive'], default: 'all', api: (v) => ['is_active', v === 'active'] },
    role: { type: 'enum', values: ['all', 'admin', 'member'], default: 'all', api: (v) => (server ? ['is_admin', v === 'admin'] : null) },
    source: { type: 'enum', values: ['all', 'local', 'ldap', 'oidc', 'saml'], default: 'all', api: (v) => (server ? ['auth_source', v] : null) },
  });

  const filters = $derived(parseFilters(query, SCHEMA));
  const clientFiltered = $derived(!server && (filters.role !== 'all' || filters.source !== 'all'));
  const keep = $derived((u) => !clientFiltered || ((filters.role === 'all' || u.is_admin === (filters.role === 'admin')) && (filters.source === 'all' || u.auth_source === filters.source)));

  const href = (f, extra = {}) => filtersHref(PATH, f, SCHEMA, extra);
  const setFilter = (patch) => navigate(href({ ...filters, ...patch }, { user: query.user }), { replace: true });

  // ---- data
  const pager = createPager((cursor, signal) => fetchPage('/users', apiParams(filters, SCHEMA), { cursor, signal, limit: PAGE }));
  const rows = $derived(pager.state.items.filter(keep));

  // Client-side filters can leave a page nearly empty: fetch up to FILL_PAGES
  // more pages per request for rows (never from inside a tracking context).
  let filling = false;
  async function fill() {
    if (filling) return;
    filling = true;
    try {
      for (let i = 0; i < FILL_PAGES && untrack(() => clientFiltered && rows.length < PAGE && pager.state.cursor); i++) await pager.more();
    } finally {
      filling = false;
    }
  }
  const apiKey = $derived(apiParams(filters, SCHEMA).toString());
  $effect(() => {
    apiKey;
    pager.reset().then(fill);
    return () => pager.abort();
  });
  // Narrowing by role or sign-in on loaded rows may need more of them.
  $effect(() => {
    filters.role;
    filters.source;
    untrack(() => pager.state.status === 'ready' && fill());
  });

  // ---- search box (debounced into the URL; follows back/forward too)
  let q = $state('');
  let timer;
  $effect(() => {
    const fromUrl = filters.q;
    untrack(() => {
      if (fromUrl !== q.trim()) {
        clearTimeout(timer);
        q = fromUrl;
      }
    });
  });
  function onSearch(v) {
    q = v;
    clearTimeout(timer);
    timer = setTimeout(() => setFilter({ q: q.trim() }), 250);
  }

  // ---- drawer and create dialog
  const openId = $derived(query.user ?? null);
  const openUser = $derived(openId ? pager.state.items.find((u) => u.id === openId) : null);
  let createOpen = $state(false);
  $effect(() => {
    if (query.new) {
      createOpen = true;
      navigate(href(filters), { replace: true });
    }
  });

  function onChanged(user) {
    pager.update((u) => (u.id === user.id ? { ...u, ...user } : u));
  }
  function onCreated(user) {
    pager.state.items = [user, ...pager.state.items];
  }
  const close = () => navigate(href(filters));
</script>

<div class="adm-head">
  <div>
    <h2>Users</h2>
    <p>Everyone with an account. Open someone to change their access, reset their password or sign them out.</p>
  </div>
  <div class="adm-actions">
    <Button variant="primary" icon="person-plus" onclick={() => (createOpen = true)}>Create user</Button>
  </div>
</div>

<div class="adm-filters" role="search" aria-label="Filter users">
  <div class="grow">
    <Input
      label="Search"
      hideLabel
      type="search"
      leadingIcon="search"
      placeholder="Search by name, username or email"
      value={q}
      oninput={(e) => onSearch(e.currentTarget.value)}
      onkeydown={(e) => e.key === 'Escape' && q && (e.preventDefault(), onSearch(''))}
    />
  </div>
  <div class="narrow">
    <Select label="Status" hideLabel value={filters.status} onchange={(e) => setFilter({ status: e.currentTarget.value })} options={[{ value: 'all', label: 'Any status' }, { value: 'active', label: 'Active' }, { value: 'inactive', label: 'Deactivated' }]} />
  </div>
  <div class="narrow">
    <Select label="Role" hideLabel value={filters.role} onchange={(e) => setFilter({ role: e.currentTarget.value })} options={[{ value: 'all', label: 'Any role' }, { value: 'admin', label: 'Administrators' }, { value: 'member', label: 'Members' }]} />
  </div>
  <div class="narrow">
    <Select label="Sign-in" hideLabel value={filters.source} onchange={(e) => setFilter({ source: e.currentTarget.value })} options={[{ value: 'all', label: 'Any sign-in' }, ...Object.entries(SOURCE_LABELS).map(([value, label]) => ({ value, label }))]} />
  </div>
  {#if isFiltered(filters, SCHEMA)}
    <Button variant="ghost" icon="x" onclick={() => ((q = ''), navigate(PATH, { replace: true }))}>Clear</Button>
  {/if}
</div>

<div class="adm-meta" aria-live="polite">
  <span>
    {#if pager.state.status === 'loading'}
      Loading…
    {:else if clientFiltered}
      {rows.length} of the {pager.state.items.length} users loaded so far match
    {:else if pager.state.total != null}
      {plural(pager.state.total, 'user')}{isFiltered(filters, SCHEMA) ? ' match' : ''}
    {:else}
      {plural(rows.length, 'user')}{pager.state.cursor ? ' so far' : ''}
    {/if}
  </span>
</div>
{#if clientFiltered && pager.state.status !== 'loading'}
  <div class="adm-note info partial" role="note">
    <Icon name="info" size={16} />
    <span>This server can't filter by role or sign-in method yet, so these filters only look at loaded users.{pager.state.cursor ? ' Load more to search further.' : ' Every user is loaded.'}</span>
  </div>
{/if}

{#if pager.state.status === 'loading'}
  <div class="adm-table-wrap" aria-hidden="true">
    {#each { length: 5 } as _}<div class="sk-row"><Skeleton circle height="28px" /><Skeleton width="30%" /><Skeleton width="20%" /></div>{/each}
  </div>
{:else if pager.state.status === 'error' && !pager.state.items.length}
  <div class="panel">
    <EmptyState icon="alert" title="Users didn't load">
      {pager.state.error}
      {#snippet actions()}<Button icon="refresh" onclick={() => pager.reset()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !rows.length}
  <div class="panel">
    <EmptyState icon="people" title={isFiltered(filters, SCHEMA) ? 'No users match' : 'No users yet'}>
      {isFiltered(filters, SCHEMA) ? 'Try a different search or clear the filters.' : 'Create the first account for your team.'}
      {#snippet actions()}
        {#if isFiltered(filters, SCHEMA)}<Button onclick={() => ((q = ''), navigate(PATH, { replace: true }))}>Clear filters</Button>{/if}
      {/snippet}
    </EmptyState>
  </div>
{:else}
  <div class="adm-table-wrap">
    <table class="adm-table">
      <caption class="visually-hidden">Users</caption>
      <thead>
        <tr>
          <th scope="col">Name</th>
          <th scope="col" class="hide-md">Email</th>
          <th scope="col">Access</th>
          <th scope="col" class="hide-sm">Sign-in</th>
          <th scope="col" class="hide-sm">Last signed in</th>
          <th scope="col" class="hide-md">Joined</th>
        </tr>
      </thead>
      <tbody>
        {#each rows as u (u.id)}
          <tr class:selected={openId === u.id} class:adm-dim={!u.is_active}>
            <td>
              <div class="who">
                <Avatar user={u} size={28} decorative />
                <div class="names">
                  <a class="adm-rowlink" href={href(filters, { user: u.id })} aria-current={openId === u.id ? 'true' : undefined}>{u.display_name || u.username}</a>
                  <span class="adm-sub mono">@{u.username}</span>
                </div>
              </div>
            </td>
            <td class="hide-md email">{u.email ?? '–'}</td>
            <td>
              <div class="tags">
                {#if u.is_admin}<Lozenge tone="accent">Admin</Lozenge>{/if}
                {#if !u.is_active}<Lozenge tone="danger">Deactivated</Lozenge>{:else if !u.is_admin}<span class="muted">Member</span>{/if}
              </div>
            </td>
            <td class="hide-sm nowrap">{SOURCE_LABELS[u.auth_source] ?? u.auth_source}</td>
            <td class="hide-sm nowrap" title={formatDateTime(u.last_login_at)}>{u.last_login_at ? relativeTime(u.last_login_at) : 'Never'}</td>
            <td class="hide-md nowrap">{formatDate(u.created_at)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if pager.state.cursor}
    <div class="adm-more" {@attach infinite(() => !clientFiltered && pager.more())}>
      <Button loading={pager.state.status === 'more'} onclick={() => pager.more().then(fill)}>Load more users</Button>
    </div>
  {/if}
{/if}

<UserDrawer id={openId} initial={openUser} {features} onclose={close} onchanged={onChanged} />
<CreateUserDialog bind:open={createOpen} oncreated={onCreated} onopen={(u) => navigate(href(filters, { user: u.id }))} />

<style>
  .who {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-width: 180px;
  }
  .names {
    min-width: 0;
  }
  .email {
    overflow-wrap: anywhere;
  }
  .tags {
    display: flex;
    gap: var(--space-1);
    flex-wrap: wrap;
  }
  .sk-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border-bottom: 1px solid var(--border);
  }
  .partial {
    margin-bottom: var(--space-3);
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
