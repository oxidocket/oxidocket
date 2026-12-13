<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { tokenize } from '../../lib/jsonTokens.js';

  /** Syntax-coloured JSON (or plain text). Text nodes only, never HTML. */
  /** @type {{ value: any, label?: string }} */
  let { value, label } = $props();
  const text = $derived(typeof value === 'string' ? value : JSON.stringify(value, null, 2));
  const tokens = $derived(typeof value === 'string' ? [{ type: 'plain', text }] : tokenize(text ?? ''));
</script>

<!-- Scrollable content must be reachable by keyboard (WCAG 2.1.1), hence the tabindex. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<pre class="json" role="region" aria-label={label ?? 'JSON'} tabindex="0"><code>{#each tokens as t}{#if t.type === 'plain'}{t.text}{:else}<span class={t.type}>{t.text}</span>{/if}{/each}</code></pre>

<style>
  .json {
    margin: 0;
    padding: var(--space-3) var(--space-4);
    max-height: 420px;
    overflow: auto;
    border-radius: var(--radius-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
    font-size: var(--text-sm);
    line-height: 1.6;
    color: var(--text-muted);
    tab-size: 2;
  }
  .key {
    color: var(--text);
  }
  .string {
    color: var(--accent);
  }
  .number {
    color: var(--info);
  }
  .literal {
    color: var(--warn);
  }
</style>
