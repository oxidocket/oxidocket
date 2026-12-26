<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Modal dialog on the native <dialog> element: the browser provides the focus
  // trap, inert background, Escape handling and top layer. Focus returns to the
  // element that opened it, or to `returnFocus()` when that names one (e.g.
  // the control that changed state; Safari doesn't focus clicked buttons, so
  // the opener can be something unrelated).
  import IconButton from './IconButton.svelte';
  import { dialogFocusTarget, giveFocus, primaryAction } from '../lib/a11y.js';

  let uid = $props.id();

  /**
   * `side` makes it a full-height sheet on the right (details drawers), `width` its width in px.
   * `header` renders above the title (e.g. an avatar).
   * @type {{ open?: boolean, title: string, description?: string, size?: 'sm'|'md'|'lg',
   *          dismissible?: boolean, onclose?: () => void, class?: string,
   *          children?: import('svelte').Snippet, footer?: import('svelte').Snippet, header?: import('svelte').Snippet,
   *          bare?: boolean, labelledby?: string, side?: boolean, width?: number,
   *          returnFocus?: () => HTMLElement | null | undefined }}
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
    header,
    bare = false,
    side = false,
    width,
    returnFocus,
  } = $props();

  /** @type {HTMLDialogElement} */
  let el;
  let opener = null;

  $effect(() => {
    if (!el) return;
    if (open && !el.open) {
      opener = document.activeElement;
      el.showModal();
      // showModal() focuses the first focusable element: the × in our header.
      // Put focus where the work is instead (see dialogFocusTarget).
      const panel = el.querySelector('.panel');
      if (panel) dialogFocusTarget(panel).focus({ preventScroll: true });
    } else if (!open && el.open) {
      el.close();
    }
  });

  function handleClose() {
    open = false;
    onclose?.();
    giveFocus(returnFocus?.() ?? opener);
    opener = null;
  }

  function handleCancel(e) {
    if (!dismissible) e.preventDefault();
  }

  // Enter in the only text field submits, even when the dialog has no <form>
  // (forms submit natively). Comboboxes keep Enter for picking an option.
  const TEXTUAL = ['text', 'search', 'email', 'url', 'number', 'password', 'tel'];
  function handleKey(e) {
    if (e.key !== 'Enter' || e.defaultPrevented || e.isComposing || e.shiftKey || e.altKey || e.metaKey || e.ctrlKey) return;
    const t = e.target;
    if (!(t instanceof HTMLInputElement) || t.form || !TEXTUAL.includes(t.type) || t.getAttribute('role') === 'combobox') return;
    const panel = el.querySelector('.panel');
    const textual = [...(panel?.querySelectorAll('input, textarea') ?? [])].filter((i) => i.tagName === 'TEXTAREA' || TEXTUAL.includes(i.type));
    if (textual.length !== 1) return;
    const action = panel && primaryAction(panel);
    if (!action) return;
    e.preventDefault();
    action.click();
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
  class:side
  style:--w={width ? `${width}px` : undefined}
  aria-labelledby="{uid}-title"
  aria-describedby={description ? `${uid}-desc` : undefined}
  onclose={handleClose}
  oncancel={handleCancel}
  onclick={handlePointer}
  onkeydown={handleKey}
>
  {#if open}
    <div class="panel">
      {#if bare}
        <h2 id="{uid}-title" class="visually-hidden">{title}</h2>
        {@render children?.()}
      {:else}
        <header>
          <div class="titles">
            {@render header?.()}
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
    width: min(var(--w), calc(100% - 32px));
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
  /* Three or more buttons can be wider than a phone, and a save that waits says why below them. */
  footer:has(> :global(:is(.btn ~ .btn ~ .btn, .hold))) {
    flex-wrap: wrap;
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
  .titles {
    min-width: 0;
  }
  /* Side sheet: full height on the right, sliding in. */
  /* 100% of the viewport *without* its scrollbar (a modal's containing block);
     100vw includes classic scrollbars and clipped the sheet's edge. */
  .side {
    width: min(var(--w), 100%);
    max-width: 100%;
    height: 100dvh;
    max-height: 100dvh;
    margin: 0 0 0 auto;
  }
  .side[open] {
    animation: slide var(--dur-3) var(--ease-out);
  }
  /* The sheet itself isn't a control; its contents show focus. */
  .dialog:focus-visible {
    outline: none;
  }
  .side .panel {
    height: 100%;
    max-height: none;
    border-radius: 0;
    border-width: 0 0 0 1px;
  }
  .side header {
    border-bottom: 1px solid var(--border);
    padding-bottom: var(--space-4);
  }
  .side h2 {
    overflow-wrap: anywhere;
  }
  .side .body {
    flex: 1;
    padding-top: var(--space-5);
    padding-bottom: var(--space-8);
  }
  @keyframes slide {
    from {
      transform: translateX(24px);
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
