<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Put a page somewhere else, in this project or space or another one: what dragging
  // does, for far places, phones and keyboards.
  import Button from '../components/Button.svelte';
  import Dialog from '../components/Dialog.svelte';
  import DialogError from '../components/DialogError.svelte';
  import Icon from '../components/Icon.svelte';
  import Select from '../components/Select.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { canWritePages } from '../lib/projects.js';
  import { childrenOf, findPages, indentOf, lineOf, subtreeOf, tooDeep, treeRows } from '../lib/pages/tree.js';
  import { pageTree } from '../state/pageTrees.svelte.js';
  import { projects } from '../state/projects.svelte.js';
  import { isMine, spaces, spaceTitle } from '../state/spaces.svelte.js';
  import { pageUi } from './actions.svelte.js';

  /** @type {{ home: import('./home.svelte.js').Home }} */
  let { home } = $props();
  const uid = $props.id();

  /** Show this many places at once; typing finds the others. */
  const MOST = 100;

  let open = $state(false);
  let page = $state.raw(/** @type {{ id: string, title: string } | null} */ (null));
  let target = $state('');
  let query = $state('');
  let active = $state(0);
  let busy = $state(false);
  let error = $state('');

  $effect(() => {
    if (!pageUi.moving) return;
    page = pageUi.moving;
    pageUi.moving = null;
    target = home.ref;
    query = '';
    active = 0;
    error = '';
    open = true;
  });

  // Out of a project is for its admins, into one for its members.
  const writable = $derived([home.space, ...spaces.items].filter((s, i, all) => s && all.findIndex((o) => o?.id === s.id) === i && !s.read_only && (s.id === home.ref || ['member', 'admin'].includes(s.my_role))));
  const choices = $derived([
    ...writable.toSorted((a, b) => Number(isMine(b)) - Number(isMine(a))).map((s) => ({ value: s.id, label: spaceTitle(s) })),
    ...projects.items.filter((p) => p.key === home.ref || canWritePages(p)).map((p) => ({ value: p.key, label: p.name })),
  ].filter((c) => c.value === home.ref || home.isAdmin));
  const same = $derived(target === home.ref);
  const store = $derived(same ? home.store : pageTree(target));
  $effect(() => {
    if (open) store.load({ force: !same });
  });

  const own = $derived(same && page ? subtreeOf(store.tree, page.id) : new Set());
  const parent = $derived(same && page ? (store.tree.byId.get(page.id)?.parent_id ?? null) : undefined);
  const everywhere = $derived(new Set(store.tree.below.keys()));
  const places = $derived.by(() => {
    const found = query.trim() ? findPages(store.tree, query).map(({ node, line }) => ({ node, depth: 1, line })) : treeRows(store.tree, everywhere).map(({ node, depth }) => ({ node, depth: depth + 1, line: [] }));
    const pages = found.filter(({ node }) => !own.has(node.id) && !(same && page && tooDeep(store.tree, page.id, node.id)));
    return query.trim() ? pages : [{ node: null, depth: 1, line: [] }, ...pages];
  });
  const shown = $derived(places.slice(0, MOST));
  const chosen = $derived(shown[Math.min(active, shown.length - 1)] ?? null);
  /** It is there already. */
  const here = $derived(same && !!chosen && (chosen.node?.id ?? null) === parent);

  function onKey(e) {
    const to = { ArrowDown: active + 1, ArrowUp: active - 1 }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      active = Math.max(0, Math.min(shown.length - 1, to));
      document.getElementById(`${uid}-${active}`)?.scrollIntoView({ block: 'nearest' });
    } else if (e.key === 'Enter' && !e.isComposing) {
      e.preventDefault();
      move();
    }
  }

  async function move() {
    if (!chosen || !page || here || busy) return;
    const to = chosen.node?.id ?? null;
    busy = true;
    error = '';
    const tell = (why) => (error = `It wasn’t moved. ${why}`);
    const done = same ? await store.move(page.id, { parent: to, index: childrenOf(store.tree, to).filter((n) => n.id !== page.id).length }, tell) : await home.store.moveAway(page.id, target, to, tell);
    busy = false;
    if (done) open = false;
  }
</script>

<Dialog bind:open title="Move {page?.title ?? 'page'}" description="The pages below it move along. Links to it keep working.">
  <div class="form">
    {#if choices.length > 1}<Select label={writable.length ? 'Project or space' : 'Project'} options={choices} bind:value={target} onchange={() => ((active = 0), (query = ''), (error = ''))} />{/if}
    {#if !home.isAdmin}<p class="note">{home.space ? `Only its owner can move pages out of ${home.name}.` : 'Only project admins can move pages to another project.'}</p>{/if}
    <label class="find">
      <span class="name">Put it inside</span>
      <span class="box">
        <Icon name="search" size={16} />
        <input
          type="text"
          role="combobox"
          aria-expanded="true"
          aria-controls="{uid}-places"
          aria-activedescendant={chosen ? `${uid}-${Math.min(active, shown.length - 1)}` : undefined}
          aria-autocomplete="list"
          placeholder="Find a page"
          data-autofocus
          bind:value={query}
          oninput={() => (active = 0)}
          onkeydown={onKey}
        />
      </span>
    </label>
    <div class="places" id="{uid}-places" role="listbox" aria-label="Places">
      {#if store.status === 'loading'}
        <div class="wait"><Skeleton lines={4} /></div>
      {:else if store.status !== 'ready'}
        <p class="none">The pages there didn’t load. {store.error}</p>
      {:else}
        {#each shown as p, i (p.node?.id ?? '')}
          <!-- svelte-ignore a11y_click_events_have_key_events (the field above has the keys) -->
          <div id="{uid}-{i}" class="place" role="option" tabindex="-1" aria-selected={chosen === p} style:padding-left="{indentOf(p.depth) + 10}px" onclick={() => (active = i)} ondblclick={move}>
            <Icon name={p.node ? 'page' : 'layers'} size={15} />
            <span class="title" dir="auto">{p.node?.title ?? 'Top level'}</span>
            {#if p.line.length}<span class="line">in {lineOf(store.tree, p.node.id).map((n) => n.title).join(' / ')}</span>{/if}
          </div>
        {:else}
          <p class="none">No page has these words in its title.</p>
        {/each}
        {#if places.length > shown.length}<p class="none">{places.length - shown.length} more. Type to find them.</p>{/if}
      {/if}
    </div>
    {#if !same}<p class="note">Pages below it that are in the trash stay in the trash of {home.name}.</p>{/if}
    {#if here}<p class="note" role="status">{page?.title} is there already.</p>{/if}
  </div>
  <DialogError message={error} />
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" loading={busy} disabled={!chosen || here} onclick={move}>Move here</Button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .find {
    display: grid;
    gap: var(--space-1-5);
  }
  .name {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .box {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    height: var(--control-md);
    padding: 0 var(--space-2-5);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text-muted);
  }
  .box:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .box input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: none;
    color: var(--text);
    font: inherit;
  }
  .places {
    height: 288px;
    overflow-y: auto;
    padding: var(--space-1);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .place {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 32px;
    padding-right: var(--space-2-5);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    cursor: pointer;
  }
  .place:hover {
    background: var(--surface-2);
  }
  .place[aria-selected='true'] {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .place :global(.icon) {
    flex: none;
  }
  .title {
    overflow: hidden;
    color: var(--text);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .place[aria-selected='true'] .title {
    color: inherit;
  }
  .line {
    flex: 1;
    min-width: 60px;
    overflow: hidden;
    font-size: var(--text-xs);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wait,
  .none {
    padding: var(--space-3);
  }
  .none,
  .note {
    margin: 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
</style>
