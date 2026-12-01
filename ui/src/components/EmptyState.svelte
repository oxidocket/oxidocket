<script>
  import Icon from './Icon.svelte';

  /** @type {{ icon?: string, title: string, children?: import('svelte').Snippet, actions?: import('svelte').Snippet, compact?: boolean }} */
  let { icon = 'inbox', title, children, actions, compact = false } = $props();
</script>

<div class="empty" class:compact>
  <div class="glyph" aria-hidden="true">
    <span class="ring"></span>
    <Icon name={icon} size={compact ? 20 : 26} />
  </div>
  <h3>{title}</h3>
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
