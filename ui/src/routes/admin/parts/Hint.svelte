<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Server hint text with `code` spans rendered as code, never as HTML.
  import { codeSegments } from '../lib/text.js';

  /** @type {{ text: string }} */
  let { text } = $props();
</script>

{#each codeSegments(text) as s}{#if s.code}<code>{s.text}</code>{:else}{s.text}{/if}{/each}

<style>
  code {
    padding: 0 4px;
    border-radius: var(--radius-xs);
    background: var(--surface-3);
    color: var(--text);
    font-size: 0.88em;
    overflow-wrap: anywhere;
  }
</style>
