<script>
  // The only place untrusted Markdown becomes HTML: renderMarkdown sanitises
  // it (lib/markdown.js). Never render issue text with {@html} anywhere else.
  import { renderMarkdown } from '../lib/markdown.js';

  /** @type {{ source: string|null|undefined, empty?: string, compact?: boolean }} */
  let { source, empty = '', compact = false } = $props();
  const html = $derived(renderMarkdown(source));
</script>

{#if html}
  <div class="md" class:compact>{@html html}</div>
{:else if empty}
  <p class="md-empty">{empty}</p>
{/if}

<style>
  .md {
    font-size: var(--text-md);
    line-height: 1.6;
    overflow-wrap: anywhere;
    max-width: 75ch;
  }
  .md > :global(:first-child) {
    margin-top: 0;
  }
  .md > :global(:last-child) {
    margin-bottom: 0;
  }
  .md :global(p),
  .md :global(ul),
  .md :global(ol),
  .md :global(blockquote),
  .md :global(pre),
  .md :global(table) {
    margin: 0 0 var(--space-3);
  }
  .compact :global(p) {
    margin-bottom: var(--space-2);
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3),
  .md :global(h4),
  .md :global(h5),
  .md :global(h6) {
    margin: var(--space-5) 0 var(--space-2);
    font-size: var(--text-lg);
  }
  .md :global(h1) {
    font-size: var(--text-xl);
  }
  .md :global(ul),
  .md :global(ol) {
    padding-left: var(--space-6);
  }
  .md :global(li + li) {
    margin-top: var(--space-1);
  }
  .md :global(li:has(> input[type='checkbox'])) {
    list-style: none;
    margin-left: calc(-1 * var(--space-5));
  }
  .md :global(input[type='checkbox']) {
    margin: 0 var(--space-2) 0 0;
    accent-color: var(--accent-solid);
    vertical-align: -1px;
  }
  .md :global(blockquote) {
    padding-left: var(--space-3);
    border-left: 3px solid var(--border-strong);
    color: var(--text-muted);
  }
  .md :global(code) {
    padding: 1px 5px;
    border-radius: var(--radius-xs);
    background: var(--surface-3);
  }
  .md :global(pre) {
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
    overflow-x: auto;
  }
  .md :global(pre code) {
    padding: 0;
    background: none;
  }
  .md :global(table) {
    border-collapse: collapse;
    display: block;
    overflow-x: auto;
  }
  .md :global(th),
  .md :global(td) {
    padding: var(--space-1-5) var(--space-3);
    border: 1px solid var(--border);
    text-align: left;
  }
  .md :global(th) {
    background: var(--surface-2);
  }
  .md :global(hr) {
    border: 0;
    border-top: 1px solid var(--border);
    margin: var(--space-4) 0;
  }
  .md :global(img) {
    max-width: 100%;
    border-radius: var(--radius-sm);
  }
  .md-empty {
    color: var(--text-faint);
    font-style: italic;
  }
</style>
