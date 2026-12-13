<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from './Icon.svelte';

  /** `level` 1 when the empty state is the whole page (404, missing project), so every page has an h1. */
  /** @type {{ icon?: string, title: string, level?: 1|2|3, children?: import('svelte').Snippet, actions?: import('svelte').Snippet, compact?: boolean }} */
  let { icon = 'inbox', title, level = 3, children, actions, compact = false } = $props();
</script>

<div class="empty" class:compact>
  <div class="glyph" aria-hidden="true">
    <span class="ring"></span>
    <Icon name={icon} size={compact ? 20 : 26} />
  </div>
  <svelte:element this={`h${level}`} class="title">{title}</svelte:element>
  {#if children}<div class="body">{@render children()}</div>{/if}
  {#if actions}<div class="actions">{@render actions()}</div>{/if}
</div>

<style>
  .empty {
    display: grid;
    justify-items: center;
    text-align: center;
    gap: var(--space-2);
    padding: var(--space-12) var(--space-6);
  }
  .compact {
    padding: var(--space-8) var(--space-4);
  }
  .glyph {
    position: relative;
    display: grid;
    place-items: center;
    width: 60px;
    height: 60px;
    margin-bottom: var(--space-2);
    border-radius: var(--radius-lg);
    color: var(--accent);
    background: var(--accent-soft);
  }
  .compact .glyph {
    width: 44px;
    height: 44px;
  }
  .ring {
    position: absolute;
    inset: -6px;
    border-radius: calc(var(--radius-lg) + 6px);
    border: 1px dashed color-mix(in srgb, var(--accent) 40%, transparent);
  }
  .title {
    font-size: var(--text-lg);
    letter-spacing: -0.005em;
  }
  .body {
    max-width: 46ch;
    color: var(--text-muted);
  }
  .actions {
    display: flex;
    gap: var(--space-2);
    margin-top: var(--space-3);
    flex-wrap: wrap;
    justify-content: center;
  }
</style>
