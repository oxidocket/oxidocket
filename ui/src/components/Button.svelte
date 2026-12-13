<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from './Icon.svelte';
  import Spinner from './Spinner.svelte';

  /**
   * @type {{
   *   variant?: 'primary'|'secondary'|'ghost'|'danger',
   *   size?: 'sm'|'md'|'lg',
   *   icon?: string, iconEnd?: string,
   *   loading?: boolean, block?: boolean,
   *   href?: string, type?: 'button'|'submit'|'reset',
   *   children?: import('svelte').Snippet,
   *   [key: string]: any
   * }}
   */
  let {
    variant = 'secondary',
    size = 'md',
    icon,
    iconEnd,
    loading = false,
    block = false,
    href,
    type = 'button',
    disabled = false,
    children,
    class: cls = '',
    ...rest
  } = $props();

  const iconSize = $derived(size === 'sm' ? 15 : 17);
</script>

{#snippet content()}
  {#if loading}
    <Spinner size={iconSize} />
  {:else if icon}
    <Icon name={icon} size={iconSize} />
  {/if}
  {#if children}<span class="label">{@render children()}</span>{/if}
  {#if iconEnd}<Icon name={iconEnd} size={iconSize} />{/if}
{/snippet}

{#if href && !disabled}
  <a {href} class="btn {variant} {size} {cls}" class:block {...rest}>{@render content()}</a>
{:else}
  <button
    {type}
    class="btn {variant} {size} {cls}"
    class:block
    class:loading
    disabled={disabled || loading}
    aria-busy={loading || undefined}
    {...rest}
  >
    {@render content()}
  </button>
{/if}

<style>
  .btn {
    --h: var(--control-md);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    height: var(--h);
    padding: 0 var(--space-3);
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    font-weight: var(--weight-medium);
    font-size: var(--text-md);
    line-height: 1;
    white-space: nowrap;
    text-decoration: none;
    cursor: pointer;
    user-select: none;
    transition:
      background-color var(--dur-1) var(--ease-out),
      border-color var(--dur-1) var(--ease-out),
      color var(--dur-1) var(--ease-out),
      transform var(--dur-1) var(--ease-out),
      box-shadow var(--dur-2) var(--ease-out);
  }
  .btn:active:not(:disabled) {
    transform: translateY(1px) scale(0.985);
  }
  .btn:disabled {
    cursor: not-allowed;
    opacity: 0.55;
  }
  .btn.loading {
    cursor: progress;
    opacity: 0.85;
  }
  .sm {
    --h: var(--control-sm);
    padding: 0 var(--space-2-5);
    font-size: var(--text-sm);
    gap: var(--space-1-5);
  }
  .lg {
    --h: var(--control-lg);
    padding: 0 var(--space-5);
    font-size: var(--text-lg);
  }
  .block {
    display: flex;
    width: 100%;
  }

  .primary {
    background: var(--accent-solid);
    color: var(--on-accent);
    box-shadow:
      var(--shadow-1),
      inset 0 1px 0 rgb(255 255 255 / 0.18);
  }
  .primary:hover:not(:disabled) {
    background: var(--accent-solid-hover);
    color: var(--on-accent);
  }

  .secondary {
    background: var(--surface-2);
    border-color: var(--control-border);
    color: var(--text);
    box-shadow: var(--hairline-highlight);
  }
  .secondary:hover:not(:disabled) {
    background: var(--surface-3);
    color: var(--text);
  }

  .ghost {
    background: transparent;
    color: var(--text-muted);
  }
  .ghost:hover:not(:disabled) {
    background: var(--surface-2);
    color: var(--text);
  }

  .danger {
    background: var(--danger-solid);
    color: var(--on-danger);
  }
  .danger:hover:not(:disabled) {
    filter: brightness(1.08);
    color: var(--on-danger);
  }

  .label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
  }
</style>
