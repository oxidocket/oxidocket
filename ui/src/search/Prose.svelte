<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A server message about OQL, with its `code` shown as code.
  import { prose } from '../lib/oql/prose.js';

  /** @type {{ text: string|null|undefined, capital?: boolean }} */
  let { text, capital = false } = $props();
</script>

{#each prose(text, { capital }) as p, i (i)}{#if p.code}<code class="oql-code">{p.t}</code>{:else}{p.t}{/if}{/each}

<style>
  .oql-code {
    font-family: var(--font-mono);
    font-size: 0.92em;
    padding: 0 3px;
    border-radius: var(--radius-xs);
    background: var(--surface-3);
    color: var(--text);
  }
</style>
