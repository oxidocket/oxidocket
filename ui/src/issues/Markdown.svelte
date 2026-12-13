<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The only place untrusted Markdown becomes HTML: renderMarkdown sanitises
  // it (lib/markdown.js). Never render issue text with {@html} anywhere else.
  import { renderMarkdown } from '../lib/markdown.js';
  import { session } from '../state/session.svelte.js';
  import { mentionNames } from '../lib/mentions.js';
  import { mentionResolver, requestMentions } from '../state/mentions.svelte.js';

  /** `project` (key): resolve @mentions of people who can see it into chips.
   * @type {{ source: string|null|undefined, empty?: string, compact?: boolean, project?: string }} */
  let { source, empty = '', compact = false, project = '' } = $props();
  const names = $derived(project ? mentionNames(source) : []);
  $effect(() => requestMentions(project, names));
  // Remote images only if you opted in (Settings, Appearance): they reveal your IP.
  const html = $derived(
    renderMarkdown(source, {
      remoteImages: session.prefs.remote_images === true,
      mentions: names.length ? mentionResolver(project) : undefined,
    }),
  );
</script>

<!-- A boundary, so one unrenderable comment never takes down the feed around it. -->
<svelte:boundary onerror={(e) => console.warn('Markdown failed to render', e)}>
  {#if html}
    <div class="markdown" class:compact>{@html html}</div>
  {:else if empty}
    <p class="markdown-empty">{empty}</p>
  {/if}
  {#snippet failed()}
    <pre class="markdown-fallback">{source}</pre>
  {/snippet}
</svelte:boundary>

<style>
  .markdown {
    font-size: var(--text-md);
    line-height: 1.6;
    overflow-wrap: anywhere;
    max-width: 75ch;
  }
  .markdown > :global(:first-child) {
    margin-top: 0;
  }
  .markdown > :global(:last-child) {
    margin-bottom: 0;
  }
  .markdown :global(p),
  .markdown :global(ul),
  .markdown :global(ol),
  .markdown :global(blockquote),
  .markdown :global(pre),
  .markdown :global(table) {
    margin: 0 0 var(--space-3);
  }
  .compact :global(p) {
    margin-bottom: var(--space-2);
  }
  .markdown :global(h1),
  .markdown :global(h2),
  .markdown :global(h3),
  .markdown :global(h4),
  .markdown :global(h5),
  .markdown :global(h6) {
    margin: var(--space-5) 0 var(--space-2);
    font-size: var(--text-lg);
  }
  .markdown :global(h1) {
    font-size: var(--text-xl);
  }
  .markdown :global(ul),
  .markdown :global(ol) {
    padding-left: var(--space-6);
  }
  .markdown :global(li + li) {
    margin-top: var(--space-1);
  }
  .markdown :global(li:has(> input[type='checkbox'])) {
    list-style: none;
    margin-left: calc(-1 * var(--space-5));
  }
  .markdown :global(input[type='checkbox']) {
    margin: 0 var(--space-2) 0 0;
    accent-color: var(--accent-solid);
    vertical-align: -1px;
  }
  .markdown :global(blockquote) {
    padding-left: var(--space-3);
    border-left: 3px solid var(--border-strong);
    color: var(--text-muted);
  }
  .markdown :global(code) {
    padding: 1px 5px;
    border-radius: var(--radius-xs);
    background: var(--surface-3);
  }
  .markdown :global(pre) {
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
    overflow-x: auto;
  }
  .markdown :global(pre code) {
    padding: 0;
    background: none;
  }
  .markdown :global(table) {
    border-collapse: collapse;
    display: block;
    overflow-x: auto;
  }
  .markdown :global(th),
  .markdown :global(td) {
    padding: var(--space-1-5) var(--space-3);
    border: 1px solid var(--border);
    text-align: left;
  }
  .markdown :global(th) {
    background: var(--surface-2);
  }
  .markdown :global(hr) {
    border: 0;
    border-top: 1px solid var(--border);
    margin: var(--space-4) 0;
  }
  .markdown :global(img) {
    max-width: 100%;
    border-radius: var(--radius-sm);
  }
  .markdown :global(.markdown-fallback),
  .markdown-fallback {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: var(--font-sans);
    max-height: 24em;
    overflow: auto;
  }
  .markdown :global(.mention) {
    padding: 0 4px;
    border-radius: var(--radius-xs);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-weight: var(--weight-medium);
    white-space: nowrap;
  }
  .markdown-empty {
    color: var(--text-faint);
    font-style: italic;
  }
  /* Phones: long code lines wrap rather than scroll sideways. */
  @media (max-width: 560px) {
    .markdown :global(pre) {
      white-space: pre-wrap;
      overflow-wrap: anywhere;
    }
  }
</style>
