<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The issues of a public project, the newest first.
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import Markdown from '../issues/Markdown.svelte';
  import PriorityIcon from '../issues/PriorityIcon.svelte';
  import TypeIcon from '../issues/TypeIcon.svelte';
  import { formatDateTime, relativeTime } from '../lib/format.js';
  import { errorText } from '../state/issues.svelte.js';
  import { publicIssues } from './view.js';

  /** @type {{ project: any }} */
  let { project } = $props();
  const SHOWN = [
    { label: 'Open', open: true, none: 'No open issues' },
    { label: 'Done', open: false, none: 'No issues are done yet' },
    { label: 'All', open: null, none: 'No issues yet' },
  ];
  let shown = $state.raw(SHOWN[0]);
  let issues = $state.raw(/** @type {any[]|null} */ (null));
  let next = $state(null);
  let busy = $state(false);
  let error = $state('');
  let asked = 0;

  async function load(more = false) {
    const mine = ++asked;
    busy = true;
    error = '';
    try {
      const page = await publicIssues(project.key, shown.open, more ? next : null);
      if (mine !== asked) return;
      issues = more ? [...issues, ...page.items] : page.items;
      next = page.next_cursor;
    } catch (e) {
      if (mine === asked) error = errorText(e);
    } finally {
      if (mine === asked) busy = false;
    }
  }
  function show(which) {
    shown = which;
    issues = null;
    load();
  }
  load();
</script>

<header class="page-header">
  <div>
    <h1 tabindex="-1" dir="auto">{project.name}</h1>
    {#if project.description}<div class="about"><Markdown source={project.description} visitor={[]} compact /></div>{/if}
  </div>
  <div class="shown" role="group" aria-label="Which issues">
    {#each SHOWN as s (s.label)}<button type="button" aria-pressed={shown === s} onclick={() => show(s)}>{s.label}</button>{/each}
  </div>
</header>

{#if issues?.length}
  <ul class="panel" role="list" aria-label="Issues">
    {#each issues as i (i.key)}
      <li>
        <TypeIcon type={i.type} />
        <span class="key">{i.key}</span>
        <a href="/issues/{i.key}" dir="auto">{i.summary}</a>
        <span class="more">
          <PriorityIcon priority={i.priority} />
          <Lozenge category={i.status.category} dotColor={i.status.color}>{i.status.name}</Lozenge>
          <time datetime={i.updated_at} title={formatDateTime(i.updated_at)}>{relativeTime(i.updated_at)}</time>
        </span>
      </li>
    {/each}
  </ul>
{:else if issues}
  <div class="panel"><EmptyState icon="ticket" level={2} title={shown.none} /></div>
{:else if !error}
  <Skeleton lines={6} />
{/if}
{#if error}<p class="problem" role="alert">{error}</p>{/if}
{#if next || error}<div class="next"><Button loading={busy} onclick={() => load(!!issues)}>{error ? 'Try again' : 'Show more'}</Button></div>{/if}

<style>
  .about {
    margin-top: var(--space-2);
    max-width: 62ch;
    color: var(--text-muted);
  }
  .shown {
    display: flex;
    gap: var(--space-1);
  }
  .shown button {
    padding: var(--space-1-5) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: none;
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .shown button[aria-pressed='true'] {
    background: var(--accent-soft);
    color: var(--text);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    padding: var(--space-3) var(--space-4);
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  li:hover {
    background: var(--surface-2);
  }
  .key {
    color: var(--text-muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  a {
    flex: 1 1 16rem;
    min-width: 0;
    color: var(--text);
    overflow-wrap: anywhere;
    text-decoration: none;
  }
  /* The whole row leads to the issue. */
  a::after {
    position: absolute;
    inset: 0;
    content: '';
  }
  .more {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  time {
    min-width: 6.5em;
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-align: right;
  }
  @media (max-width: 640px) {
    time {
      text-align: left;
    }
  }
  .next {
    margin-top: var(--space-4);
  }
  .problem {
    margin-top: var(--space-4);
    color: var(--danger);
  }
</style>
