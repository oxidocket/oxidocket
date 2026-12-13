<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A field value that opens a Picker when activated: the sidebar fields,
  // the create dialog and the bulk bar use it. `show()` opens it from a
  // keyboard shortcut.
  import Picker from './Picker.svelte';

  /** @type {{ label: string, items: any[], value?: any, multi?: boolean, disabled?: boolean, create?: any,
   *           onselect: (v: any) => void, children: import('svelte').Snippet, variant?: 'field'|'chip'|'cell'|'button',
   *           width?: number, placeholder?: string, emptyText?: string, onopen?: () => void, onquery?: (q: string) => void, localFilter?: boolean, live?: boolean, describedby?: string }} */
  let {
    label,
    items,
    value = null,
    multi = false,
    disabled = false,
    create,
    onselect,
    children,
    variant = 'field',
    width,
    placeholder,
    emptyText,
    onopen,
    onquery,
    localFilter = true,
    live = false,
    describedby,
  } = $props();

  let open = $state(false);
  /** @type {HTMLButtonElement} */ let btn = $state();

  export function show() {
    if (disabled) return;
    btn?.focus({ preventScroll: true });
    onopen?.();
    open = true;
  }
</script>

<button
  bind:this={btn}
  type="button"
  class="pick {variant}"
  aria-haspopup="listbox"
  aria-expanded={open}
  aria-label={label}
  aria-describedby={describedby}
  {disabled}
  onclick={(e) => {
    e.stopPropagation();
    open ? (open = false) : show();
  }}
>
  {@render children()}
</button>
<Picker bind:open anchor={btn} {label} {items} {value} {multi} {create} {onselect} {width} {placeholder} {emptyText} {onquery} {localFilter} {live} />

<style>
  .pick {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    max-width: 100%;
    border: 1px solid transparent;
    background: none;
    color: inherit;
    text-align: left;
    cursor: pointer;
    border-radius: var(--radius-sm);
  }
  .pick:disabled {
    cursor: default;
  }
  .field {
    width: 100%;
    min-height: 32px;
    padding: var(--space-1) var(--space-2);
    margin-left: calc(-1 * var(--space-2));
  }
  .field:not(:disabled):hover,
  .pick[aria-expanded='true'] {
    background: var(--surface-3);
  }
  .chip {
    height: 30px;
    padding: 0 var(--space-2-5);
    border-color: var(--border-strong);
    background: var(--surface);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .chip:not(:disabled):hover {
    border-color: var(--control-border);
  }
  .cell {
    padding: 2px;
  }
  .cell:not(:disabled):hover {
    background: var(--surface-3);
  }
  .button {
    height: var(--control-sm);
    padding: 0 var(--space-2-5);
    border-color: var(--border-strong);
    background: var(--surface-2);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .button:hover {
    background: var(--surface-3);
  }
</style>
