<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Links to other issues, grouped by relationship ("blocks", "relates to").
  import Icon from '../../components/Icon.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Button from '../../components/Button.svelte';
  import Select from '../../components/Select.svelte';
  import PickButton from '../PickButton.svelte';
  import { tick } from 'svelte';
  import { api } from '../../lib/api.js';
  import { withNew } from '../../lib/lists.js';
  import { parseIssueKey } from '../../lib/issueFilters.js';
  import { stripBidi } from '../../lib/text.js';
  import { issuePaths } from '../../lib/prefetch.js';
  import { fetchSection, LINK_KINDS, errorText, failToast } from '../../state/issues.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { openIssue } from '../jump.js';

  /** @type {{ issue: any, meta: any, rev?: number }} */
  let { issue, meta, level = 3, rev = 0 } = $props();

  let links = $state.raw([]);
  let adding = $state(false);
  let kind = $state('relates_to');
  let options = $state.raw([]);
  /** @type {any} */ let picker = $state();
  /** @type {HTMLElement} */ let section = $state();
  const path = $derived(issuePaths(issue.key).links);
  const groups = $derived(LINK_KINDS.map((k) => ({ ...k, links: links.filter((l) => l.kind === k.id) })).filter((g) => g.links.length));

  $effect(() => {
    rev;
    const ctrl = new AbortController();
    fetchSection(path, { signal: ctrl.signal }).then((l) => (links = l)).catch(() => {});
    return () => ctrl.abort();
  });

  let timer;
  function search(q) {
    clearTimeout(timer);
    // A typed key is offered at once, so Enter never picks a stale result.
    const now = parseIssueKey(q);
    if (now && now !== issue.key) options = [{ id: now, label: `Link ${now}`, icon: 'link' }];
    timer = setTimeout(async () => {
      const params = new URLSearchParams({ limit: '30', order: 'updated' });
      if (q) params.set('q', q);
      const page = await api.get(`/projects/${encodeURIComponent(meta.key)}/issues?${params}`).catch(() => ({ items: [] }));
      const found = page.items
        .filter((i) => i.id !== issue.id)
        .map((i) => ({ id: i.key, label: i.summary, hint: i.key, icon: i.type.icon, iconColor: i.type.color, keywords: i.key }));
      // Issues of other projects can be linked by typing their key.
      // An exact key comes first; other projects' issues can be linked by key.
      const typed = parseIssueKey(q);
      const exact = found.find((f) => f.id === typed);
      const rest = found.filter((f) => f !== exact);
      if (exact) options = [exact, ...rest];
      else options = typed && typed !== issue.key ? [{ id: typed, label: `Link ${typed}`, icon: 'link' }, ...rest] : rest;
    }, 150);
  }

  async function add(target) {
    if (!target) return;
    try {
      await api.post(path, { kind, issue: target });
      links = await api.get(path);
      adding = false;
      // Focus lands on the new link (else the Link button), not the page.
      await tick();
      const row = section?.querySelector(`a[href="/issues/${encodeURIComponent(target)}"]`);
      (row ?? section?.querySelector('.add'))?.focus();
    } catch (e) {
      failToast(`Couldn't link ${target}`, e);
    }
  }

  async function remove(link) {
    const at = path;
    links = links.filter((l) => l.id !== link.id);
    try {
      await api.delete(`${at}/${link.id}`);
    } catch (e) {
      if (at === path) links = withNew(links, link);
      failToast(`Couldn't remove the link`, e);
    }
  }

  function startAdding() {
    adding = true;
    search('');
    queueMicrotask(() => picker?.show());
  }
</script>

{#if links.length || meta.canEdit}
  <section class="links" aria-labelledby="links-h" bind:this={section}>
    <header>
      <svelte:element this={`h${level}`} id="links-h" class="heading">Linked issues</svelte:element>
      {#if meta.canEdit && !adding}
        <button type="button" class="add" onclick={startAdding}><Icon name="link" size={15} />Link</button>
      {/if}
    </header>

    {#if adding}
      <div class="adder">
        <Select label="Relationship" hideLabel bind:value={kind} options={LINK_KINDS.map((k) => ({ value: k.id, label: `This issue ${k.label}` }))} />
        <PickButton
          bind:this={picker}
          variant="button"
          label="Issue to link"
          items={options}
          placeholder="Search, or type a key like OXI-12…"
          emptyText="No matching issues"
          onquery={search}
          localFilter={false}
          onselect={add}
          width={360}
        >
          <Icon name="search" size={15} />Choose an issue
        </PickButton>
        <Button size="sm" variant="ghost" onclick={() => (adding = false)}>Cancel</Button>
      </div>
    {/if}

    {#each groups as g (g.id)}
      <svelte:element this={`h${level + 1}`} class="kind">{g.label}</svelte:element>
      <ul>
        {#each g.links as l (l.id)}
          <li>
            <a href="/issues/{encodeURIComponent(l.issue.key)}" onclick={(e) => (e.preventDefault(), openIssue(l.issue.key))} class:done={l.issue.status.category === 'done'}>
              <span class="key mono">{l.issue.key}</span>
              <span class="summary">{stripBidi(l.issue.summary)}</span>
              <Lozenge category={l.issue.status.category} dotColor={l.issue.status.color}>{l.issue.status.name}</Lozenge>
            </a>
            {#if meta.canEdit}<IconButton icon="x" size="sm" label="Remove link to {l.issue.key}" onclick={() => remove(l)} />{/if}
          </li>
        {/each}
      </ul>
    {:else}
      {#if !adding}<p class="empty">No links yet.</p>{/if}
    {/each}
  </section>
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    margin-bottom: var(--space-2);
  }
  .heading {
    font-size: var(--text-md);
  }
  .kind {
    margin: var(--space-3) 0 var(--space-1);
    font-family: var(--font-sans);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--text-muted);
  }
  .kind:first-letter {
    text-transform: uppercase;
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
  .adder {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-2);
  }
  .adder :global(.field) {
    min-width: 200px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    border-radius: var(--radius-sm);
  }
  li:hover {
    background: var(--surface-2);
  }
  a {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 34px;
    padding: 0 var(--space-2);
    color: var(--text);
    text-decoration: none;
  }
  .key {
    flex: none;
    color: var(--text-muted);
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
