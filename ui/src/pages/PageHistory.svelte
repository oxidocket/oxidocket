<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The versions of a page: what each changed, how it read, and the way back.
  // Which version shows is part of the address, so it can be shared.
  import { tick, untrack } from 'svelte';
  import Avatar from '../components/Avatar.svelte';
  import Badge from '../components/Badge.svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Select from '../components/Select.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { api } from '../lib/api.js';
  import { withMore } from '../lib/lists.js';
  import { formatDateTime, relativeTime } from '../lib/format.js';
  import { stripBidi } from '../lib/text.js';
  import { failToast } from '../state/issues.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { saved } from '../state/toasts.svelte.js';
  import PageDiff from './PageDiff.svelte';
  import PageText from './PageText.svelte';

  /** @type {{ home: import('./home.svelte.js').Home, open: import('../state/openPage.svelte.js').OpenPage, query: Record<string, string> }} */
  let { home, open, query } = $props();
  const page = $derived(open.page);
  const latest = $derived(page.version);
  const url = $derived(`/pages/${page.id}/versions`);

  let list = $state.raw(/** @type {any[]} */ ([]));
  let next = $state(/** @type {string|null} */ (null));
  let status = $state('loading');
  let error = $state('');
  let more = $state(false);
  let busy = $state(false);

  /** A busy page has more than a thousand versions. */
  const MANY = 100;
  /** The address the list came from. */
  let of = '';

  const number = (text) => (/^\d+$/.test(text ?? '') ? Number(text) : null);
  const version = $derived(number(query.version) ?? latest);
  // Against the version before it, unless you choose another.
  const compare = $derived(number(query.compare) ?? version - 1);
  const full = $derived(query.show === 'text' || compare < 1);

  async function load(cursor = null) {
    const from = url;
    try {
      const got = await api.get(`${from}?limit=${MANY}${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`);
      // Another page is open by now.
      if (from !== url) return;
      const items = got.items.map((v) => ({ ...v, title: stripBidi(v.title) }));
      const newest = of === url ? list[0]?.version : undefined;
      // New ones go on top of the older ones that are already here.
      const joins = !cursor && newest && items.some((v) => v.version === newest);
      of = url;
      const number = (v) => v.version;
      if (joins) list = withMore(items.filter((v) => v.version > newest), list, number);
      else {
        list = withMore(cursor ? list : [], items, number);
        next = got.next_cursor;
      }
      status = 'ready';
    } catch (e) {
      if (from !== url) return;
      if (cursor) failToast("Older versions didn't load", e);
      else [status, error] = ['error', e?.message ?? ''];
    }
  }
  // Again when a new version comes in while you look.
  $effect(() => {
    void [url, latest];
    untrack(load);
  });
  async function loadMore() {
    more = true;
    await load(next);
    more = false;
  }

  /** Versions never change: keep those we have read. */
  const texts = new Map();
  const textOf = (n) => {
    const k = `${url}/${n}`;
    if (!texts.has(k)) {
      const got = api.get(k).then((v) => ({ ...v, title: stripBidi(v.title) }));
      got.catch(() => texts.delete(k));
      texts.set(k, got);
    }
    return texts.get(k);
  };
  let attempt = $state(0);
  const shown = $derived((void attempt, Promise.all([textOf(version), full ? null : textOf(compare)])));

  function show(changes) {
    const q = new URLSearchParams({ view: 'history' });
    const at = { version, compare: number(query.compare), show: query.show, ...changes };
    if (at.version !== latest) q.set('version', String(at.version));
    if (at.compare && at.compare !== at.version - 1) q.set('compare', String(at.compare));
    if (at.show === 'text') q.set('show', 'text');
    navigate(`${page.path}?${q}`, { replace: true, scroll: false });
  }

  /** @type {HTMLElement} */ let versions = $state();
  function step(by) {
    const at = list.findIndex((v) => v.version === version);
    // One from the address may not be in the list yet.
    const to = at < 0 ? version - by : list[at + by]?.version;
    if (!to || to > latest) return;
    show({ version: to, compare: null });
    tick().then(() => versions?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' }));
  }

  async function restore() {
    const before = page;
    busy = true;
    try {
      const now = await api.post(`${url}/${version}/restore`);
      open.adopt(now);
      const undo = async () => open.adopt(await api.patch(`/pages/${before.id}`, { version: now.version, title: before.title, body: before.body }));
      saved(`Version ${version}`, { verb: 'restored', undo });
      navigate(now.path);
    } catch (e) {
      failToast(`Version ${version} wasn't restored`, e, restore);
    } finally {
      busy = false;
    }
  }

  const nameOf = (v) => v?.author?.display_name || v?.author?.username || 'Someone';
  const others = $derived(list.filter((v) => v.version !== version).map((v) => ({ value: v.version, label: `Version ${v.version}, ${relativeTime(v.created_at)}` })));

  $effect(() =>
    registerCommands([
      { id: 'history-older', title: 'Older version', group: 'Page history', keys: 'j', palette: false, run: () => step(1) },
      { id: 'history-newer', title: 'Newer version', group: 'Page history', keys: 'k', palette: false, run: () => step(-1) },
      { id: 'history-back', title: 'Back to the page', group: 'Page history', keys: 'escape', icon: 'chevron-left', run: () => navigate(page.path) },
    ]),
  );
</script>

<header class="head">
  <div class="grow">
    <h1 tabindex="-1">History</h1>
    <p dir="auto">{page.title}</p>
  </div>
  <Button href={page.path}>Back to the page</Button>
</header>

{#if status === 'error'}
  <div class="panel">
    <EmptyState level={2} icon="alert" title="The history didn’t load">
      {error}
      {#snippet actions()}<Button icon="refresh" onclick={() => load()}>Try again</Button>{/snippet}
    </EmptyState>
  </div>
{:else}
  <div class="history">
    <nav class="versions" aria-label="Versions" bind:this={versions}>
      {#if status === 'loading'}<Skeleton lines={6} />{/if}
      <ol role="list">
        {#each list as v (v.version)}
          <li>
            <button type="button" aria-current={v.version === version ? 'true' : undefined} onclick={() => show({ version: v.version, compare: null })}>
              <Avatar user={v.author} size={24} decorative />
              <span class="about">
                <span class="who">{nameOf(v)}</span>
                <span class="when"><time datetime={v.created_at} title={formatDateTime(v.created_at)}>{relativeTime(v.created_at)}</time></span>
              </span>
              {#if v.version === latest}<Badge>Current</Badge>{/if}
              <span class="number"><span class="visually-hidden">{'Version '}</span>{v.version}</span>
            </button>
          </li>
        {/each}
      </ol>
      {#if next}<Button size="sm" variant="ghost" loading={more} onclick={loadMore}>Show older versions</Button>{/if}
    </nav>

    <section class="version" aria-label="Version {version}">
      <div class="bar">
        <div class="switch" role="group" aria-label="Show">
          <button type="button" aria-pressed={!full} disabled={compare < 1} onclick={() => show({ show: null })}>What changed</button>
          <button type="button" aria-pressed={full} onclick={() => show({ show: 'text' })}>Full text</button>
        </div>
        {#if !full && others.length}
          <Select class="against" label="Compared with" hideLabel aria-label="Compare with" options={others} bind:value={() => compare, (n) => show({ compare: n })} />
        {/if}
        <span class="grow"></span>
        {#if version !== latest && home.canEdit && !page.deleted_at}<Button icon="history" loading={busy} onclick={restore}>Restore version {version}</Button>{/if}
      </div>
      {#await shown}
        <Skeleton lines={8} />
      {:then [now, before]}
        {#if before}
          <PageDiff from={before} to={now} />
        {:else}
          <h2 class="old-title" dir="auto">{now.title}</h2>
          {#if now.body.trim()}<PageText source={now.body} project={home.project} links={false} />{:else}<p class="none">This version has no text.</p>{/if}
        {/if}
      {:catch e}
        {#if e?.status === 404}
          <EmptyState level={2} icon="search" title="There is no version {version} of this page">
            {#snippet actions()}<Button onclick={() => show({ version: latest, compare: null })}>Show the latest</Button>{/snippet}
          </EmptyState>
        {:else}
          <EmptyState level={2} icon="alert" title="This version didn’t load">
            {e?.message}
            {#snippet actions()}<Button icon="refresh" onclick={() => attempt++}>Try again</Button>{/snippet}
          </EmptyState>
        {/if}
      {/await}
    </section>
  </div>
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
  .head p {
    margin: 0;
    overflow: hidden;
    color: var(--text-muted);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .history {
    display: grid;
    grid-template-columns: 248px minmax(0, 1fr);
    gap: var(--space-8);
    align-items: start;
  }
  .versions {
    position: sticky;
    top: calc(var(--topbar-height) + var(--space-4));
    display: grid;
    gap: var(--space-2);
    max-height: calc(100dvh - var(--topbar-height) - var(--space-8));
    overflow-y: auto;
  }
  ol {
    display: grid;
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li button {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    width: 100%;
    min-height: 48px;
    padding: var(--space-1-5) var(--space-2-5);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    text-align: left;
    cursor: pointer;
  }
  li button:hover {
    background: var(--surface-2);
  }
  li button[aria-current] {
    background: var(--surface-3);
  }
  li button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .about {
    display: grid;
    flex: 1;
    min-width: 0;
  }
  .who {
    overflow: hidden;
    font-weight: var(--weight-medium);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .when,
  .number {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .number {
    font-variant-numeric: tabular-nums;
  }
  .version {
    min-width: 0;
    max-width: 54rem;
  }
  .bar {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-3);
    margin-bottom: var(--space-5);
  }
  .switch {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface);
  }
  .switch button {
    height: 28px;
    padding: 0 var(--space-3);
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .switch button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .switch button[aria-pressed='true'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .old-title {
    margin-bottom: var(--space-5);
    font-size: 1.875rem;
    letter-spacing: -0.025em;
    overflow-wrap: anywhere;
  }
  .none {
    color: var(--text-muted);
  }
  @media (max-width: 820px) {
    .history {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--space-5);
    }
    .versions {
      position: static;
      max-height: 208px;
      padding-bottom: var(--space-3);
      border-bottom: 1px solid var(--border);
    }
  }
</style>
