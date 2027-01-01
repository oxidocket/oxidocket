<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The public pages of a project: one to read with the others beside it, or, without
  // one, all of them.
  import { untrack } from 'svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Markdown from '../issues/Markdown.svelte';
  import { formatDateTime, relativeTime } from '../lib/format.js';
  import { buildPath } from '../lib/pages/paths.js';
  import { buildTree, childrenOf, expandTo, lineOf, treeRows } from '../lib/pages/tree.js';
  import PageText from '../pages/PageText.svelte';
  import { onArrival } from '../state/arrival.svelte.js';

  /** @type {{ project: any, nodes: import('../lib/pages/tree.js').PageNode[], page?: any }} */
  let { project, nodes, page } = $props();
  const tree = $derived(buildTree(nodes));
  const here = $derived(page && nodes.find((n) => n.short_id === page.short_id));
  const below = $derived(here ? childrenOf(tree, here.id) : []);
  const line = $derived(here ? lineOf(tree, here.id) : []);
  let expanded = $state.raw(new Set());
  $effect(() => {
    const [t, id] = [tree, here?.id];
    if (id) expanded = expandTo(t, untrack(() => expanded), id).add(id);
  });
  const rows = $derived(treeRows(tree, expanded));
  const toggle = (id) => {
    const now = new Set(expanded);
    if (!now.delete(id)) now.add(id);
    expanded = now;
  };
  const hrefOf = (n) => buildPath({ project: project.key }, [...lineOf(tree, n.id), n].map((x) => x.slug), n.short_id);

  /** @type {PageText} */ let text = $state();
  onArrival((hash) => {
    if (hash) setTimeout(() => text?.goTo(hash), 60);
  });
</script>

{#snippet list()}
  <ul role="list">
    {#each rows as { node, depth, parent, expanded: open } (node.id)}
      <li style:padding-left="{(depth - 1) * 16}px">
        {#if parent}
          <button type="button" aria-expanded={open} aria-label="Pages inside {node.title}" onclick={() => toggle(node.id)}><Icon name={open ? 'chevron-down' : 'chevron-right'} size={14} /></button>
        {:else}<span class="room"></span>{/if}
        <a href={hrefOf(node)} aria-current={node.id === here?.id ? 'page' : undefined} dir="auto">{node.title}</a>
      </li>
    {/each}
  </ul>
{/snippet}

{#if page}
  <div class="layout">
    <nav class="beside" aria-label="Pages">{@render list()}</nav>
    <article>
      <nav class="trail" aria-label="Pages above this one">
        <a href="/projects/{encodeURIComponent(project.key)}/pages">Pages</a>
        {#each line as n (n.id)}<Icon name="chevron-right" size={13} /><a href={hrefOf(n)} dir="auto">{n.title}</a>{/each}
      </nav>
      <h1 tabindex="-1" dir="auto">{page.title}</h1>
      <p class="when">Changed <time datetime={page.updated_at} title={formatDateTime(page.updated_at)}>{relativeTime(page.updated_at)}</time></p>
      {#if page.body.trim()}<PageText bind:this={text} source={page.body} visitor={page.attachments} />{:else}<p class="when">This page has no text yet.</p>{/if}
      {#if below.length}
        <section aria-labelledby="inside">
          <h2 id="inside">Inside this page</h2>
          <ul role="list">{#each below as n (n.id)}<li><a href={hrefOf(n)} dir="auto">{n.title}</a></li>{/each}</ul>
        </section>
      {/if}
    </article>
  </div>
{:else}
  <header class="page-header">
    <div>
      <h1 tabindex="-1" dir="auto">{project.name}</h1>
      {#if project.description}<div class="when"><Markdown source={project.description} visitor={[]} compact /></div>{/if}
    </div>
  </header>
  {#if nodes.length}
    <nav class="panel outline" aria-label="Pages">{@render list()}</nav>
  {:else}
    <div class="panel"><EmptyState icon="page" level={2} title="No pages yet" /></div>
  {/if}
{/if}

<style>
  .layout {
    display: grid;
    grid-template-columns: 220px minmax(0, 46rem);
    gap: var(--space-10);
    align-items: start;
  }
  .beside {
    position: sticky;
    top: calc(var(--topbar-height) + var(--space-6));
    max-height: calc(100dvh - var(--topbar-height) - var(--space-12));
    overflow-y: auto;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1);
  }
  li a {
    flex: 1;
    min-width: 0;
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-md);
    color: var(--text-muted);
    overflow-wrap: anywhere;
    text-decoration: none;
  }
  li a:hover,
  li a[aria-current] {
    color: var(--text);
  }
  li a[aria-current] {
    background: var(--accent-soft);
  }
  li button,
  .room {
    flex: none;
    width: 24px;
    height: 28px;
  }
  li button {
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .outline {
    padding: var(--space-4);
  }
  .outline a {
    color: var(--text);
  }
  .trail {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .trail a {
    color: inherit;
  }
  h1 {
    margin-top: var(--space-2);
    overflow-wrap: anywhere;
  }
  .when {
    margin: var(--space-2) 0 var(--space-6);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  section {
    margin-top: var(--space-10);
  }
  h2 {
    margin-bottom: var(--space-2);
    font-size: var(--text-lg);
  }
  section a {
    padding-left: 0;
  }
  @media (max-width: 860px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
    /* "Pages" above the title leads to all of them. */
    .beside {
      display: none;
    }
  }
</style>
