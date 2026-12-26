<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Personal spaces: your own, or how to get one, and those of others you can read.
  import { tick } from 'svelte';
  import Avatar from '../components/Avatar.svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { api } from '../lib/api.js';
  import { withMore } from '../lib/lists.js';
  import { basePath, pagesHref } from '../lib/pages/paths.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { instance } from '../state/instance.svelte.js';
  import { failToast } from '../state/issues.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { loadSpaces, mySpace, sharedSpaces, spaces } from '../state/spaces.svelte.js';
  import { saved } from '../state/toasts.svelte.js';
  import CreateSpace from '../spaces/CreateSpace.svelte';
  import SpaceList from '../spaces/SpaceList.svelte';

  const mine = $derived(mySpace());
  const shared = $derived(sharedSpaces());
  const on = $derived(instance.personal_spaces_enabled !== false);
  $effect(() => {
    loadSpaces();
  });

  // Those that everyone can read: many, perhaps, so the server searches them.
  let query = $state('');
  let found = $state.raw({ q: '', items: /** @type {any[]} */ ([]), next: /** @type {string|null} */ (null), status: 'loading' });
  let asked = 0;
  async function find(q, cursor = null) {
    const turn = ++asked;
    try {
      const page = await api.get(`/spaces?limit=50${q ? `&q=${encodeURIComponent(q)}` : ''}${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      if (turn !== asked) return;
      const items = (page.items ?? page).filter((s) => !s.shared_with_me && !s.access_expires_at);
      found = { q, items: cursor ? withMore(found.items, items) : items, next: page.next_cursor ?? null, status: 'ready' };
    } catch (e) {
      if (turn !== asked) return;
      if (cursor) failToast('The other spaces didn’t load', e);
      else found = { q, items: [], next: null, status: 'error' };
    }
  }
  $effect(() => {
    void spaces.items; // one more is shared with you, or one less
    const q = query.trim();
    const timer = setTimeout(() => find(q), q ? 200 : 0);
    return () => clearTimeout(timer);
  });
  const others = $derived(found.items.length > 0 || !!found.next || !!found.q || !!query.trim() || found.status === 'error');

  let sharedHeading = $state();
  async function leave(space) {
    const yes = await confirmAction({
      title: `Leave ${space.name}?`,
      body: `It is not shared with you any more${space.visibility === 'internal' ? ', though everyone who is signed on can still read it' : ''}. Only its owner can share it with you again.`,
      confirmLabel: 'Leave',
      danger: true,
    });
    if (!yes) return;
    try {
      await api.delete(`/projects/${space.id}/members/${session.user.id}`);
      await loadSpaces({ force: true });
      saved(space.name, { verb: 'is not shared with you any more' });
      // The button that was pressed is gone.
      await tick();
      sharedHeading?.focus();
    } catch (e) {
      failToast(`You didn’t leave ${space.name}`, e);
    }
  }
</script>

<div class="page spaces">
  <header>
    <h1 tabindex="-1">Spaces</h1>
    <p>Pages that belong to a person, not to a project.</p>
  </header>

  {#if spaces.status === 'error'}
    <div class="panel">
      <EmptyState level={2} icon="alert" title="Your spaces didn’t load">
        {#snippet actions()}<Button icon="refresh" onclick={() => loadSpaces({ force: true })}>Try again</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if spaces.status !== 'ready'}
    <div class="panel wait" aria-busy="true" aria-label="Loading spaces"><Skeleton lines={4} /></div>
  {:else}
    {#if mine}
      <section class="panel mine" aria-labelledby="mine-h">
        <Avatar user={session.user} size={44} decorative />
        <div class="grow">
          <h2 id="mine-h"><a href={basePath({ space: mine.name })}>My space</a></h2>
          <p><Icon name={mine.visibility === 'internal' ? 'users' : 'lock'} size={14} />{!on ? 'Personal spaces are switched off here: you can only read it.' : mine.visibility === 'internal' ? 'Everyone signed on can read it' : 'Only you and people you choose can read it'}</p>
        </div>
        <Button href={pagesHref({ space: mine.name }, { view: 'settings' })}>{on ? 'Share' : 'Export'}</Button>
        <Button variant="primary" href={basePath({ space: mine.name })}>Open</Button>
      </section>
    {:else if on}
      <CreateSpace />
    {:else}
      <div class="panel"><EmptyState level={2} icon="page" title="Personal spaces are switched off here">An administrator can switch them on.</EmptyState></div>
    {/if}

    {#if on}
      <section aria-labelledby="shared-h">
        <h2 id="shared-h" tabindex="-1" bind:this={sharedHeading}>Shared with you</h2>
        {#if shared.length}<SpaceList items={shared} label="Spaces shared with you" onleave={leave} />
        {:else}<p class="none">When someone shares their space with you, you find it here.</p>{/if}
      </section>
      {#if others}
        <section aria-labelledby="open-h">
          <div class="bar">
            <h2 id="open-h">Open to everyone</h2>
            <label class="find">
              <Icon name="search" size={16} />
              <span class="visually-hidden">Find a space by its name or owner</span>
              <input type="search" placeholder="Find a space or a person" bind:value={query} />
            </label>
          </div>
          {#if found.items.length}<SpaceList items={found.items} label="Spaces open to everyone" />
          {:else if found.status === 'error'}<p class="none">They didn’t load. <button type="button" class="link" onclick={() => find(query.trim())}>Try again</button></p>
          {:else if found.status === 'ready' && !found.next}<p class="none" role="status">No such space.</p>{/if}
          {#if found.next}<div class="more"><Button variant="ghost" onclick={() => find(found.q, found.next)}>Show more</Button></div>{/if}
        </section>
      {/if}
    {/if}
  {/if}
</div>

<style>
  .spaces {
    display: grid;
    gap: var(--space-8);
    max-width: 820px;
  }
  h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  h1:focus,
  #shared-h:focus {
    outline: none;
  }
  header p,
  .none {
    margin: 0;
    color: var(--text-muted);
  }
  section > h2,
  .bar h2 {
    font-size: var(--text-lg);
  }
  section > h2 {
    margin-bottom: var(--space-3);
  }
  .mine {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-3);
    padding: var(--space-5);
  }
  .grow {
    flex: 1;
    min-width: 200px;
  }
  .mine h2 {
    font-size: var(--text-lg);
  }
  .mine h2 a {
    color: var(--text);
    text-decoration: none;
  }
  .mine h2 a:hover {
    text-decoration: underline;
  }
  .mine p {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0;
    color: var(--text-muted);
  }
  .mine p :global(.icon) {
    flex: none;
  }
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
    margin-bottom: var(--space-3);
  }
  .find {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex: 0 1 280px;
    height: var(--control-md);
    padding: 0 var(--space-2-5);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text-muted);
  }
  .find:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .find input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: none;
    color: var(--text);
    font: inherit;
  }
  .wait {
    padding: var(--space-5);
  }
  .more {
    margin-top: var(--space-3);
    text-align: center;
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    cursor: pointer;
    text-decoration: underline;
  }
</style>
