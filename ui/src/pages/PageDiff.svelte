<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Two versions as one text: what went is struck out, what came is marked.
  // Not by color alone, and said in words for screen readers.
  import { diffText, sections, summary } from '../lib/pages/diff.js';

  /** @type {{ from: { title: string, body: string }, to: { title: string, body: string } }} */
  let { from, to } = $props();
  const MOST = 1500;

  const title = $derived(from.title === to.title ? null : diffText(from.title, to.title));
  const rows = $derived(diffText(from.body, to.body));
  let limit = $state(MOST);
  let unfolded = $state.raw(new Set());
  $effect.pre(() => {
    void [from, to];
    limit = MOST;
    unfolded = new Set();
  });
  const parts = $derived(sections(rows.slice(0, limit)));
</script>

{#snippet line(row)}
  <div class="line {row.type}" dir="auto">
    <span class="sign" aria-hidden="true">{{ add: '+', del: '−', change: '±', same: '' }[row.type]}</span>
    {#if row.type === 'add'}<ins><span class="visually-hidden">{'Added: '}</span>{row.text || ' '}</ins>
    {:else if row.type === 'del'}<del><span class="visually-hidden">{'Removed: '}</span>{row.text || ' '}</del>
    {:else if row.parts}<p>{#each row.parts as p, i (i)}{#if p.type === 'add'}<ins><span class="visually-hidden">{' added: '}</span>{p.text}</ins>{:else if p.type === 'del'}<del><span class="visually-hidden">{' removed: '}</span>{p.text}</del>{:else}{p.text}{/if}{/each}</p>
    {:else}<p>{row.text || ' '}</p>{/if}
  </div>
{/snippet}

<p class="summary" role="status">{title ? 'Title changed. ' : ''}{summary(rows)}</p>
{#if title}<div class="diff title">{#each title as row, i (i)}{@render line(row)}{/each}</div>{/if}
{#if rows.some((r) => r.type !== 'same')}
  <div class="diff">
    {#each parts as s, i (i)}
      {#if s.folded && !unfolded.has(i)}
        <button type="button" class="fold" onclick={() => (unfolded = new Set([...unfolded, i]))}>Show {s.rows.length} unchanged lines</button>
      {:else}
        {#each s.rows as row, j (j)}{@render line(row)}{/each}
      {/if}
    {/each}
    {#if rows.length > limit}<button type="button" class="fold" onclick={() => (limit += MOST)}>Show the next lines ({rows.length - limit} left)</button>{/if}
  </div>
{/if}

<style>
  .summary {
    margin: 0 0 var(--space-3);
    color: var(--text-muted);
  }
  .diff {
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface);
    line-height: 1.6;
  }
  .diff.title {
    margin-bottom: var(--space-3);
    font-family: var(--font-display);
    font-size: var(--text-xl);
    font-weight: var(--weight-bold);
  }
  .line {
    display: grid;
    grid-template-columns: 28px minmax(0, 1fr);
    padding: 1px var(--space-3) 1px 0;
  }
  .line > :last-child {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .same {
    color: var(--text-muted);
  }
  .sign {
    text-align: center;
    color: var(--text-muted);
    user-select: none;
  }
  .add {
    background: var(--accent-soft);
  }
  .del {
    background: var(--danger-soft);
  }
  .add .sign,
  .add > ins {
    color: var(--accent-soft-text);
    text-decoration: none;
  }
  .del .sign,
  .del > del {
    color: var(--danger);
  }
  .change ins,
  .change del {
    padding: 0 2px;
    border-radius: 3px;
  }
  .change ins {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    text-decoration: underline;
    text-decoration-thickness: 1px;
    text-underline-offset: 3px;
  }
  .change del {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .fold {
    display: block;
    width: 100%;
    padding: var(--space-1-5) var(--space-3) var(--space-1-5) 28px;
    border: 0;
    border-block: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }
  .fold:first-child {
    border-top: 0;
  }
  .fold:last-child {
    border-bottom: 0;
  }
  .fold:hover {
    color: var(--text);
  }
  .fold:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
</style>
