<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A public issue. Nobody's name is in what the server sends.
  import { untrack } from 'svelte';
  import Badge from '../components/Badge.svelte';
  import Button from '../components/Button.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import Markdown from '../issues/Markdown.svelte';
  import PriorityIcon from '../issues/PriorityIcon.svelte';
  import TypeIcon from '../issues/TypeIcon.svelte';
  import { formatDate, formatDateTime, relativeTime } from '../lib/format.js';
  import { failToast } from '../state/issues.svelte.js';
  import { publicComments } from './view.js';

  /** `first`: the first comments. `base`: the address of the project.
   * @type {{ issue: any, first: { items: any[], next_cursor?: string|null }, base: string }} */
  let { issue, first, base } = $props();
  let comments = $state.raw(untrack(() => first.items));
  let next = $state(untrack(() => first.next_cursor));
  let busy = $state(false);
  async function more() {
    busy = true;
    try {
      const page = await publicComments(issue.key, next);
      comments = [...comments, ...page.items];
      next = page.next_cursor;
    } catch (e) {
      failToast('', e);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet time(at)}<time datetime={at} title={formatDateTime(at)}>{relativeTime(at)}</time>{/snippet}

<article>
  <p class="where">
    <TypeIcon type={issue.type} /><a href={base}>{issue.project_name}</a><span>{issue.key}</span>
    {#if issue.parent}<span>part of <a href="/issues/{issue.parent.key}" dir="auto">{issue.parent.key} {issue.parent.summary}</a></span>{/if}
  </p>
  <h1 tabindex="-1" dir="auto">{issue.summary}</h1>
  <dl>
    <div><dt>Status</dt><dd><Lozenge category={issue.status.category} dotColor={issue.status.color}>{issue.status.name}</Lozenge></dd></div>
    <div><dt>Priority</dt><dd><PriorityIcon priority={issue.priority} labelled /></dd></div>
    {#if issue.labels.length}<div><dt>Labels</dt><dd class="labels">{#each issue.labels as l (l)}<Badge>{l}</Badge>{/each}</dd></div>{/if}
    {#if issue.due_date}<div><dt>Due</dt><dd>{formatDate(`${issue.due_date}T00:00:00`)}</dd></div>{/if}
    <div><dt>Created</dt><dd>{@render time(issue.created_at)}</dd></div>
    <div><dt>Updated</dt><dd>{@render time(issue.updated_at)}</dd></div>
  </dl>
  <div class="text" dir="auto"><Markdown source={issue.description} visitor={issue.attachments} empty="No description." /></div>

  <section aria-labelledby="comments">
    <h2 id="comments">Comments</h2>
    {#each comments as c (c.id)}
      <article class="comment" aria-label="Comment">
        <p><strong>Team member</strong> {@render time(c.created_at)}{#if c.edited}<span>edited</span>{/if}</p>
        <div dir="auto"><Markdown source={c.body} visitor={c.attachments} /></div>
      </article>
    {:else}
      <p class="none">No comments yet.</p>
    {/each}
    {#if next}<Button loading={busy} onclick={more}>Show more comments</Button>{/if}
  </section>
</article>

<style>
  article {
    max-width: 46rem;
  }
  .where {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  h1 {
    margin-top: var(--space-2);
    overflow-wrap: anywhere;
  }
  dl {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4) var(--space-8);
    margin: var(--space-5) 0 var(--space-8);
  }
  dt {
    margin-bottom: var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0;
  }
  .labels {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  section {
    display: grid;
    gap: var(--space-4);
    justify-items: start;
    margin-top: var(--space-10);
  }
  h2 {
    font-size: var(--text-lg);
  }
  .comment {
    width: 100%;
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .comment > p {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  strong {
    color: var(--text);
  }
  .none {
    color: var(--text-muted);
  }
</style>
