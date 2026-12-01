<script>
  // A side sheet for details (a user, a job) on the native <dialog>: the
  // browser provides the focus trap, inert background, Escape and top layer,
  // as in Dialog.svelte. Focus returns to the element that opened it.
  import IconButton from './IconButton.svelte';

  let uid = $props.id();

  /**
   * @type {{ open?: boolean, title: string, description?: string, width?: number, onclose?: () => void,
   *          children?: import('svelte').Snippet, footer?: import('svelte').Snippet, header?: import('svelte').Snippet }}
   */
  let { open = $bindable(false), title, description, width = 520, onclose, children, footer, header } = $props();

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

  function handlePointer(e) {
    if (e.target === el) open = false;
  }
</script>

<dialog
  bind:this={el}
  class="drawer"
  style:--w="{width}px"
  aria-labelledby="{uid}-title"
  aria-describedby={description ? `${uid}-desc` : undefined}
  onclose={handleClose}
  onclick={handlePointer}
>
  {#if open}
    <div class="sheet">
      <header>
        <div class="titles">
          {@render header?.()}
          <h2 id="{uid}-title">{title}</h2>
          {#if description}<p id="{uid}-desc">{description}</p>{/if}
        </div>
        <IconButton icon="x" label="Close" size="sm" tip={false} onclick={() => (open = false)} />
      </header>
      <div class="body">{@render children?.()}</div>
      {#if footer}<footer>{@render footer()}</footer>{/if}
    </div>
  {/if}
</dialog>

<style>
  .drawer {
    width: min(var(--w), 100vw);
    max-width: 100vw;
    height: 100dvh;
    max-height: 100dvh;
    margin: 0 0 0 auto;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    overflow: visible;
  }
  .drawer::backdrop {
    background: var(--scrim);
  }
  .drawer[open] {
    animation: slide var(--dur-3) var(--ease-out);
  }
  .drawer[open]::backdrop {
    animation: fade var(--dur-2) var(--ease-out);
  }
  .sheet {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--overlay);
    border-left: 1px solid var(--border-strong);
    box-shadow: var(--shadow-3);
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-5) var(--space-4) var(--space-4) var(--space-6);
    border-bottom: 1px solid var(--border);
  }
  .titles {
    min-width: 0;
  }
  h2 {
    overflow-wrap: anywhere;
  }
  header p {
    margin-top: var(--space-1);
    color: var(--text-muted);
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: var(--space-5) var(--space-6) var(--space-8);
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-6);
    border-top: 1px solid var(--border);
    background: var(--surface-2);
  }
  @keyframes slide {
    from {
      transform: translateX(24px);
      opacity: 0;
    }
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @media (max-width: 560px) {
    header,
    .body,
    footer {
      padding-left: var(--space-4);
      padding-right: var(--space-4);
    }
  }
</style>
