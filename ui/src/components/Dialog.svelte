<script>
  // Modal dialog on the native <dialog> element: the browser provides the focus
  // trap, inert background, Escape handling and top layer. Focus returns to the
  // element that opened it.
  import IconButton from './IconButton.svelte';

  let uid = $props.id();

  /**
   * @type {{ open?: boolean, title: string, description?: string, size?: 'sm'|'md'|'lg',
   *          dismissible?: boolean, onclose?: () => void, class?: string,
   *          children?: import('svelte').Snippet, footer?: import('svelte').Snippet, header?: import('svelte').Snippet,
   *          bare?: boolean, labelledby?: string }}
   */
  let {
    open = $bindable(false),
    title,
    description,
    size = 'md',
    dismissible = true,
    onclose,
    class: cls = '',
    children,
    footer,
    bare = false,
  } = $props();

  /** @type {HTMLDialogElement} */
  let el;
  let opener = null;

  $effect(() => {
    if (!el) return;
    if (open && !el.open) {
      opener = document.activeElement;
      el.showModal();
    } else if (!open && el.open) {
      el.close();
    }
  });

  function handleClose() {
    open = false;
    onclose?.();
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    opener = null;
  }

  function handleCancel(e) {
    if (!dismissible) e.preventDefault();
  }

  // Close on a click that lands on the backdrop (the dialog box itself, outside the panel).
  function handlePointer(e) {
    if (dismissible && e.target === el) open = false;
  }
</script>

<dialog
  bind:this={el}
  class="dialog {size} {cls}"
  class:bare
  aria-labelledby="{uid}-title"
  aria-describedby={description ? `${uid}-desc` : undefined}
  onclose={handleClose}
  oncancel={handleCancel}
  onclick={handlePointer}
>
  {#if open}
    <div class="panel">
      {#if bare}
        <h2 id="{uid}-title" class="visually-hidden">{title}</h2>
        {@render children?.()}
      {:else}
        <header>
          <div>
            <h2 id="{uid}-title">{title}</h2>
            {#if description}<p id="{uid}-desc">{description}</p>{/if}
          </div>
          {#if dismissible}<IconButton icon="x" label="Close" size="sm" tip={false} onclick={() => (open = false)} />{/if}
        </header>
        <div class="body">{@render children?.()}</div>
        {#if footer}<footer>{@render footer()}</footer>{/if}
      {/if}
    </div>
  {/if}
</dialog>

<style>
  .dialog {
    --w: 520px;
    width: min(var(--w), calc(100vw - 32px));
    max-height: min(86vh, 820px);
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    overflow: visible;
  }
  .sm {
    --w: 420px;
  }
  .lg {
    --w: 720px;
  }
  .dialog::backdrop {
    background: var(--scrim);
    backdrop-filter: blur(3px);
  }
  .dialog[open] {
    animation: rise var(--dur-3) var(--ease-out);
  }
  .dialog[open]::backdrop {
    animation: fade var(--dur-2) var(--ease-out);
  }
  .panel {
    display: flex;
    flex-direction: column;
    max-height: inherit;
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-xl);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
    overflow: hidden;
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-5) var(--space-5) var(--space-3) var(--space-6);
  }
  header p {
    margin-top: var(--space-1-5);
    color: var(--text-muted);
  }
  .body {
    padding: var(--space-2) var(--space-6) var(--space-6);
    overflow-y: auto;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: var(--space-4) var(--space-6);
    border-top: 1px solid var(--border);
    background: var(--surface-2);
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(8px) scale(0.98);
    }
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @media (max-width: 560px) {
    .body,
    header,
    footer {
      padding-left: var(--space-4);
      padding-right: var(--space-4);
    }
  }
</style>
