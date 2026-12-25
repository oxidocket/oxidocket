<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Accessible dropdown menu (WAI-ARIA menu button pattern): arrow keys,
  // Home/End, type-ahead, Escape returns focus to the trigger.
  import { tick } from 'svelte';
  import Icon from './Icon.svelte';
  import Kbd from './Kbd.svelte';
  import { place, viewport } from '../lib/position.js';

  let uid = $props.id();

  /**
   * @typedef {{ label: string, icon?: string, onSelect?: () => void, href?: string, danger?: boolean,
   *             shortcut?: string, checked?: boolean, disabled?: boolean } | { separator: true } | { heading: string }} MenuItem
   * @type {{ items: MenuItem[], placement?: string, label: string, triggerClass?: string,
   *          trigger: import('svelte').Snippet, header?: import('svelte').Snippet, width?: number, tabindex?: number }}
   */
  let { items, placement = 'bottom-end', label, triggerClass = '', trigger, header, width = 228, tabindex } = $props();

  let open = $state(false);
  let placed = $state(false);
  let pos = $state({ top: 0, left: 0, placement: 'bottom-end' });
  /** @type {HTMLButtonElement} */ let btn;
  /** @type {HTMLDivElement} */ let menu = $state();
  const actionable = $derived(items.map((it, i) => ({ it, i })).filter(({ it }) => 'label' in it && !it.disabled));

  function focusAt(index) {
    const nodes = menu?.querySelectorAll('[role^="menuitem"]:not([aria-disabled="true"])');
    if (!nodes?.length) return;
    nodes[(index + nodes.length) % nodes.length].focus();
  }
  const current = () => [...(menu?.querySelectorAll('[role^="menuitem"]:not([aria-disabled="true"])') ?? [])].indexOf(document.activeElement);

  async function show(focusLast = false) {
    placed = false;
    open = true;
    await tick();
    // The top layer escapes any ancestor that would otherwise become the
    // containing block for position: fixed (filters, transforms, backdrop-filter).
    menu?.showPopover?.();
    requestAnimationFrame(() => {
      if (!menu) return;
      pos = place(btn.getBoundingClientRect(), { width: menu.offsetWidth, height: menu.offsetHeight }, placement, viewport());
      placed = true;
      tick().then(() => focusAt(focusLast ? -1 : 0));
    });
  }
  function hide(returnFocus = true) {
    open = false;
    if (returnFocus) btn?.focus();
  }

  function select(item) {
    hide(!item.href);
    item.onSelect?.();
  }

  function onTriggerKey(e) {
    if (['ArrowDown', 'Enter', ' '].includes(e.key)) {
      e.preventDefault();
      show();
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      show(true);
    }
  }

  let typed = '';
  let typedTimer;
  function onMenuKey(e) {
    const i = current();
    if (e.key === 'ArrowDown') focusAt(i + 1);
    else if (e.key === 'ArrowUp') focusAt(i - 1);
    else if (e.key === 'Home') focusAt(0);
    else if (e.key === 'End') focusAt(-1);
    else if (e.key === 'Escape') hide();
    else if (e.key === 'Tab') return hide(false);
    else if (e.key.length === 1 && /\S/.test(e.key)) {
      clearTimeout(typedTimer);
      typed += e.key.toLowerCase();
      typedTimer = setTimeout(() => (typed = ''), 600);
      const idx = actionable.findIndex(({ it }) => it.label.toLowerCase().startsWith(typed));
      if (idx >= 0) focusAt(idx);
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }

  function onWindowPointer(e) {
    if (open && !menu?.contains(e.target) && !btn?.contains(e.target)) hide(false);
  }
</script>

<svelte:window onpointerdown={onWindowPointer} onresize={() => open && hide(false)} />

<button
  bind:this={btn}
  type="button"
  class="menu-trigger {triggerClass}"
  {tabindex}
  aria-haspopup="menu"
  aria-expanded={open}
  aria-controls={open ? `${uid}-menu` : undefined}
  aria-label={label}
  onclick={() => (open ? hide() : show())}
  onkeydown={onTriggerKey}
>
  {@render trigger()}
</button>

{#if open}
  <div
    bind:this={menu}
    id="{uid}-menu"
    class="menu"
    role="menu"
    popover="manual"
    tabindex="-1"
    aria-label={label}
    style:top="{pos.top}px"
    style:left="{pos.left}px"
    style:width="{width}px"
    style:visibility={placed ? null : 'hidden'}
    data-placement={pos.placement}
    onkeydown={onMenuKey}
  >
    {#if header}<div class="menu-header">{@render header()}</div>{/if}
    {#each items as item, i (i)}
      {#if 'separator' in item}
        <div class="sep" role="separator"></div>
      {:else if 'heading' in item}
        <div class="heading" role="presentation">{item.heading}</div>
      {:else}
        {@const role = item.checked === undefined ? 'menuitem' : 'menuitemradio'}
        {#if item.href}
          <a {role} class="item" class:danger={item.danger} href={item.href} tabindex="-1" onclick={() => select(item)}>
            {@render body(item)}
          </a>
        {:else}
          <button
            type="button"
            {role}
            class="item"
            class:danger={item.danger}
            tabindex="-1"
            aria-checked={item.checked}
            aria-disabled={item.disabled || undefined}
            onclick={() => !item.disabled && select(item)}
          >
            {@render body(item)}
          </button>
        {/if}
      {/if}
    {/each}
  </div>
{/if}

{#snippet body(item)}
  {#if item.icon}<Icon name={item.icon} size={16} />{/if}
  <span class="text">{item.label}</span>
  {#if item.checked}<Icon name="check" size={16} class="tick" />{/if}
  {#if item.shortcut}<Kbd keys={item.shortcut} subtle />{/if}
{/snippet}

<style>
  .menu-trigger {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    cursor: pointer;
    border-radius: var(--radius-sm);
  }
  .menu {
    position: fixed;
    inset: auto;
    margin: 0;
    overflow: visible;
    color: var(--text);
    z-index: var(--z-popover);
    padding: var(--space-1);
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
    animation: pop var(--dur-2) var(--ease-out);
    transform-origin: top right;
  }
  .menu[data-placement^='top'] {
    transform-origin: bottom right;
  }
  .menu[data-placement$='start'] {
    transform-origin: top left;
  }
  .menu-header {
    padding: var(--space-2) var(--space-2-5) var(--space-2);
    border-bottom: 1px solid var(--border);
    margin-bottom: var(--space-1);
  }
  .item {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    width: 100%;
    min-height: 32px;
    padding: 0 var(--space-2-5);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font-size: var(--text-md);
    text-align: left;
    text-decoration: none;
    cursor: pointer;
  }
  .item :global(.icon) {
    color: var(--text-muted);
  }
  .item:hover,
  .item:focus-visible {
    background: var(--surface-3);
    outline: none;
    color: var(--text);
  }
  .item:focus-visible {
    box-shadow: inset 0 0 0 1px var(--focus);
  }
  .item.danger,
  .item.danger :global(.icon) {
    color: var(--danger);
  }
  .item[aria-disabled='true'] {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .text {
    flex: 1;
  }
  .item :global(.tick) {
    color: var(--accent);
  }
  .sep {
    height: 1px;
    margin: var(--space-1) 0;
    background: var(--border);
  }
  .heading {
    padding: var(--space-2) var(--space-2-5) var(--space-1);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.96) translateY(-2px);
    }
  }
</style>
