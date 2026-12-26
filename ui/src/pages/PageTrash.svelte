<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Deleted pages of a project: bring them back, or delete them for good.
  import { untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { api } from '../lib/api.js';
  import { withMore } from '../lib/lists.js';
  import { formatDateTime, relativeTime } from '../lib/format.js';
  import { pagesHref, permanentPath } from '../lib/pages/paths.js';
  import { stripBidi } from '../lib/text.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { failToast } from '../state/issues.svelte.js';
  import { live } from '../state/live.svelte.js';
  import { saved } from '../state/toasts.svelte.js';

  /** @type {{ home: import('./home.svelte.js').Home, projectId: string | null }} */
  let { home, projectId } = $props();

  let items = $state.raw(/** @type {any[]} */ ([]));
  let next = $state(/** @type {string|null} */ (null));
  let status = $state('loading');
  let error = $state('');
  let busy = $state(/** @type {string|null} */ (null));
  let asked = 0;

  async function load(cursor = null) {
    const mine = ++asked;
    try {
      const got = await api.get(`/projects/${encodeURIComponent(home.ref)}/pages/trash?limit=50${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      if (mine !== asked) return;
      items = withMore(cursor ? items : [], got.items.map((p) => ({ ...p, title: stripBidi(p.title) })));
      next = got.next_cursor;
      status = 'ready';
    } catch (e) {
      if (mine !== asked) return;
      if (status === 'ready') return failToast("The trash didn't load", e);
      status = 'error';
      error = e?.message ?? '';
    }
  }
  $effect(() => {
    void home.ref;
    untrack(load);
  });
  $effect(() => {
    if (!projectId) return;
    return live.subscribe([`project:${projectId}`], (ev) => ['resync', 'page.deleted', 'page.restored'].includes(ev.kind) && load());
  });

  /** @type {HTMLElement} */ let heading = $state();
  const drop = (id) => {
    items = items.filter((p) => p.id !== id);
    // The button that had focus went with its row.
    heading?.focus({ preventScroll: true });
  };

  async function restore(p) {
    busy = p.id;
    try {
      await api.post(`/pages/${p.id}/restore`);
      drop(p.id);
      home.store.load({ force: true });
      const undo = async () => {
        await api.delete(`/pages/${p.id}`);
        await Promise.all([load(), home.store.load({ force: true })]);
      };
      saved(p.title, { verb: 'restored', undo });
    } catch (e) {
      failToast(`${p.title} wasn't restored`, e, () => restore(p));
    } finally {
      busy = null;
    }
  }

  async function destroy(p) {
    const along = p.pages - 1;
    const yes = await confirmAction({
      title: `Delete ${p.title} for good?`,
      body: `${along ? `The page, the ${along === 1 ? 'page' : `${along} pages`} below it and their history` : 'The page and its history'} are deleted for everyone. This can't be undone.`,
      confirmLabel: 'Delete for good',
      cancelLabel: 'Keep it',
      danger: true,
    });
    if (!yes) return;
    busy = p.id;
    try {
      await api.delete(`/pages/${p.id}?permanent=true`);
      drop(p.id);
      saved(p.title, { verb: 'deleted for good' });
    } catch (e) {
      failToast(`${p.title} wasn't deleted`, e);
    } finally {
      busy = null;
    }
  }
</script>

<header class="head">
  <div class="grow">
    <h1 tabindex="-1" bind:this={heading}>Trash</h1>
    <p>Deleted pages of {home.name}. After 30 days they are deleted for good.</p>
  </div>
  <Button href={pagesHref(home.base)}>Back to pages</Button>
</header>

{#if status === 'loading'}
  <div class="panel wait" aria-busy="true" aria-label="Loading the trash"><Skeleton lines={5} /></div>
{:else if status === 'error'}
  <div class="panel">
    <EmptyState level={2} icon="alert" title="The trash didn’t load">
      {error}
      {#snippet actions()}<Button icon="refresh" onclick={() => load()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else if !items.length}
  <div class="panel"><EmptyState level={2} icon="trash" title="The trash is empty">Pages you move to trash wait here for 30 days, with everything inside them.</EmptyState></div>
{:else}
  <ul class="panel list" role="list">
    {#each items as p (p.id)}
      <li>
        <Icon name="page" size={18} />
        <div class="about">
          <a href={permanentPath(p.short_id)} dir="auto">{p.title}</a>
          <p>
            {p.deleted_by ? `${p.deleted_by.display_name || p.deleted_by.username} deleted it` : 'Deleted'} <time datetime={p.deleted_at} title={formatDateTime(p.deleted_at)}>{relativeTime(p.deleted_at)}</time>{p.pages > 1 ? `, with ${p.pages - 1} ${p.pages === 2 ? 'page' : 'pages'} inside` : ''}
          </p>
        </div>
        <div class="actions">
          <Button size="sm" loading={busy === p.id} disabled={!home.canEdit} aria-label="Restore {p.title}" onclick={() => restore(p)}>Restore</Button>
          {#if home.isAdmin}<Button size="sm" variant="ghost" disabled={!home.canEdit || busy === p.id} aria-label="Delete for good: {p.title}" onclick={() => destroy(p)}>Delete for good</Button>{/if}
        </div>
      </li>
    {/each}
  </ul>
  {#if next}<div class="more"><Button variant="ghost" onclick={() => load(next)}>Show more</Button></div>{/if}
{/if}

<style>
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin-bottom: var(--space-6);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  h1:focus {
    outline: none;
  }
  .head p {
    margin: 0;
    color: var(--text-muted);
  }
  .wait {
    padding: var(--space-5);
  }
  .list {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-3) var(--space-4);
    color: var(--text-muted);
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .about {
    flex: 1;
    min-width: 180px;
  }
  .about a {
    color: var(--text);
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
    text-decoration: none;
  }
  .about a:hover {
    text-decoration: underline;
  }
  .about p {
    margin: 0;
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    gap: var(--space-1);
  }
  .more {
    margin-top: var(--space-3);
    text-align: center;
  }
</style>
