<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The pages and issues that mention a page, or the pages that mention an
  // issue. The server leaves out what you cannot see without a word, so
  // nothing here says that there might be more. Without any, it is not there.
  import { tick } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import { openIssue } from '../issues/jump.js';
  import { api } from '../lib/api.js';
  import { withMore } from '../lib/lists.js';
  import { shouldIntercept } from '../lib/router.js';
  import { cleanTitle } from '../lib/text.js';
  import { placeOf, titleOf } from '../pages/cards.js';
  import { onAccessLost } from '../state/access.svelte.js';
  import { live } from '../state/live.svelte.js';

  /** `path`: of the list in the API; `project`: the id of the project whose changes to follow; `level`: of the heading.
   * @type {{ path: string, project?: string|null, level?: number, big?: boolean }} */
  let { path, project = null, level = 2, big = false } = $props();

  const PAGE = 10;
  /** The most the API gives at once. */
  const MOST = 200;
  /** Texts are saved in bursts. */
  const LOOK_AGAIN_MS = 1500;
  /** A list this old (ms) is asked for again when someone comes back to the tab. */
  const FRESH = 30_000;
  /** What can add or remove a mention, or change how one is listed. */
  const TEXTS = ['description', 'summary', 'status'];

  let rows = $state.raw([]);
  let next = $state(null);
  let busy = $state(false);
  let failed = $state(false);
  /** @type {HTMLElement} */ let list = $state();
  let ctrl = new AbortController();
  let askedAt = 0;

  /** An issue's list has nothing but the cards of pages. */
  const read = (res) => (res.items ?? []).map((i) => (i.kind ? { ...i, id: (i.page ?? i.ticket).id } : { page: i, id: i.id }));
  async function load(limit) {
    ctrl.abort();
    askedAt = Date.now();
    const mine = (ctrl = new AbortController());
    busy = false;
    const res = await api.get(`${path}?limit=${limit}`, { signal: mine.signal }).catch(() => null);
    if (!res || mine.signal.aborted) return;
    rows = read(res);
    next = res.next_cursor;
    failed = false;
  }
  $effect(() => {
    void path;
    rows = [];
    next = null;
    load(PAGE);
    return () => ctrl.abort();
  });

  async function more() {
    const { signal } = ctrl;
    busy = true;
    const res = await api.get(`${path}?limit=${PAGE}&cursor=${encodeURIComponent(next)}`, { signal }).catch(() => null);
    if (signal.aborted) return;
    busy = false;
    failed = !res;
    if (!res) return;
    const from = rows.length;
    rows = withMore(rows, read(res));
    next = res.next_cursor;
    await tick();
    list?.querySelectorAll('a')[from]?.focus();
  }

  let timer;
  function lookAgain() {
    clearTimeout(timer);
    timer = setTimeout(() => load(Math.min(MOST, Math.max(PAGE, rows.length))), LOOK_AGAIN_MS);
  }
  $effect(() => () => clearTimeout(timer));
  // What was in a project you lost goes; the others are looked at again when you are back.
  onAccessLost(lookAgain);
  const onBack = () => document.visibilityState === 'visible' && Date.now() - askedAt > FRESH && lookAgain();
  // Mentions from the same project, which are most, show up by themselves.
  $effect(() => {
    if (!project) return;
    return live.subscribe([`project:${project}`], ({ kind, data }) => {
      const matters = kind === 'resync' || kind === 'revoked' || /^(page|comment)\./.test(kind) || kind === 'issue.created' || kind === 'issue.deleted' || (kind === 'issue.updated' && data?.fields?.some((f) => TEXTS.includes(f)));
      if (matters) lookAgain();
    });
  });

  function openTicket(e, key) {
    if (!shouldIntercept(e, e.currentTarget, location.origin)) return;
    e.preventDefault();
    openIssue(key);
  }
</script>

<svelte:document onvisibilitychange={onBack} />

{#if rows.length}
  <section class:big aria-labelledby="mentioned-in">
    <svelte:element this={`h${level}`} id="mentioned-in" class="heading">Mentioned in</svelte:element>
    <ul role="list" bind:this={list}>
      {#each rows as { id, page, ticket } (id)}
        <li>
          {#if page}
            <a href={page.path}>
              <Icon name="page" size={16} />
              <span class="title" dir="auto">{titleOf(page)}</span>
              <span class="place">{placeOf(page)}</span>
            </a>
          {:else}
            <a href="/issues/{encodeURIComponent(ticket.key)}" onclick={(e) => openTicket(e, ticket.key)}>
              <Icon name="ticket" size={16} />
              <span class="mono key">{ticket.key}</span>
              <span class="title" dir="auto">{cleanTitle(ticket.summary)}</span>
              <Lozenge category={ticket.status.category} dotColor={ticket.status.color}>{ticket.status.name}</Lozenge>
            </a>
          {/if}
        </li>
      {/each}
    </ul>
    {#if next}
      <div class="more">
        <Button size="sm" variant="ghost" loading={busy} onclick={more}>Show more</Button>
        {#if failed}<span role="alert">The rest didn’t load.</span>{/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .heading {
    margin-bottom: var(--space-2);
    font-size: var(--text-md);
  }
  ul {
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--border);
    list-style: none;
  }
  li {
    border-bottom: 1px solid var(--border);
  }
  a {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 38px;
    color: var(--text-muted);
    text-decoration: none;
  }
  a :global(.icon),
  .key,
  a :global(.lozenge) {
    flex: none;
  }
  a:hover .title {
    text-decoration: underline;
  }
  .title,
  .place {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .title {
    flex: 1 1 auto;
    color: var(--text);
  }
  /* The title gives way last. */
  .place {
    flex: 0 10 auto;
    font-size: var(--text-sm);
  }
  .key {
    font-size: var(--text-xs);
  }
  .more {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin-top: var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  /* Below the text of a page, like the list of the pages inside it. */
  .big {
    margin-top: var(--space-12);
  }
  .big .heading {
    font-size: var(--text-lg);
  }
  .big a {
    min-height: 44px;
  }
</style>
