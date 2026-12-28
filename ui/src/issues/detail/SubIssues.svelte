<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Child issues with a progress bar; add one with the create dialog.
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Avatar from '../../components/Avatar.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import TypeIcon from '../TypeIcon.svelte';
  import { api } from '../../lib/api.js';
  import { fetchSection, issueStore } from '../../state/issues.svelte.js';
  import { issuePaths } from '../../lib/prefetch.js';
  import { openCreateIssue } from '../../state/issueUi.svelte.js';
  import { followIssueLink } from '../jump.js';

  /** @type {{ issue: any, meta: any, level?: number, rev?: number }} `level`: of the heading */
  let { issue, meta, level: heading = 3, rev = 0 } = $props();

  let children = $state.raw(null);
  const level = $derived(meta.types.find((t) => t.id === issue.type.id)?.level ?? 0);
  const childType = $derived([...meta.types].filter((t) => t.level < level).sort((a, b) => b.level - a.level)[0]);
  const done = $derived(children?.filter((c) => c.status.category === 'done').length ?? 0);

  const path = $derived(issuePaths(issue.key).children);
  const parentId = $derived(issue.id);
  $effect(() => {
    rev;
    const ctrl = new AbortController();
    fetchSection(path, { signal: ctrl.signal })
      .then((page) => (children = issueStore.putMany(page.items)))
      .catch((e) => e.name !== 'AbortError' && (children = []));
    return () => ctrl.abort();
  });

  // Keep rows in step with the shared store: edits made elsewhere, new
  // sub-issues (from the create dialog, or live from the project list) and
  // issues moved to another parent.
  $effect(() =>
    issueStore.subscribe((id, view) => {
      if (!children) return;
      const mine = view?.parent?.id === parentId;
      const known = children.some((c) => c.id === id);
      if (mine) children = known ? children.map((c) => (c.id === id ? view : c)) : [...children, view];
      else if (known) children = children.filter((c) => c.id !== id);
    }),
  );
</script>

{#if children === null}
  <Skeleton lines={2} />
{:else if children.length || (childType && meta.canEdit)}
  <section class="subs" aria-labelledby="subs-h">
    <header>
      <svelte:element this={`h${heading}`} id="subs-h" class="heading">Sub-issues</svelte:element>
      {#if children.length}
        <span class="count">{done} of {children.length} done</span>
        <span class="bar" role="progressbar" aria-label="Sub-issues done" aria-valuemin="0" aria-valuemax={children.length} aria-valuenow={done}>
          <span style:width="{(done / children.length) * 100}%"></span>
        </span>
      {/if}
      {#if childType && meta.canEdit}
        <button type="button" class="add" onclick={() => openCreateIssue({ projectKey: meta.key, parent: issue.key, typeId: childType.id })}>
          <Icon name="plus" size={15} />Add
        </button>
      {/if}
    </header>
    {#if children.length}
      <ul>
        {#each children as c (c.id)}
          <li>
            <a href="/issues/{encodeURIComponent(c.key)}" onclick={(e) => followIssueLink(e, e.currentTarget)} class:done={c.status.category === 'done'}>
              <TypeIcon type={c.type} size={15} />
              <span class="key mono">{c.key}</span>
              <span class="summary">{c.summary}</span>
              {#if c.assignee}<Avatar user={c.assignee} size={20} />{/if}
              <Lozenge category={c.status.category} dotColor={c.status.color}>{c.status.name}</Lozenge>
            </a>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="empty">Break this down into smaller pieces of work.</p>
    {/if}
  </section>
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin-bottom: var(--space-2);
  }
  .heading {
    font-size: var(--text-md);
  }
  .count {
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .bar {
    flex: 1;
    max-width: 160px;
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--surface-3);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent-solid);
    transition: width var(--dur-3) var(--ease-out);
  }
  .add {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    margin-left: auto;
    padding: 2px var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--accent);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .add:hover {
    background: var(--surface-3);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    overflow: hidden;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  a {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 38px;
    padding: 0 var(--space-3);
    color: var(--text);
    text-decoration: none;
  }
  a:hover {
    background: var(--surface-2);
  }
  .key {
    color: var(--text-muted);
    flex: none;
  }
  .summary {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .done .summary {
    color: var(--text-muted);
    text-decoration: line-through;
    text-decoration-color: var(--border-strong);
  }
  .empty {
    color: var(--text-faint);
    font-size: var(--text-sm);
  }
</style>
