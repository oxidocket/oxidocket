<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from './Icon.svelte';
  import { tooltip } from '../lib/tooltip.js';

  /**
   * An icon-only button. `label` is required: it is the accessible name and the tooltip.
   * @type {{ icon: string, label: string, shortcut?: string, size?: 'sm'|'md', variant?: 'ghost'|'secondary',
   *          pressed?: boolean, tip?: boolean, placement?: string, [key: string]: any }}
   */
  let {
    icon,
    label,
    shortcut,
    size = 'md',
    variant = 'ghost',
    pressed,
    tip = true,
    placement = 'bottom',
    class: cls = '',
    ...rest
  } = $props();
</script>

<button
  type="button"
  class="icon-btn {size} {variant} {cls}"
  aria-label={label}
  aria-pressed={pressed}
  {@attach tooltip(tip ? label : '', { placement, shortcut })}
  {...rest}
>
  <Icon name={icon} size={size === 'sm' ? 16 : 18} />
</button>

<style>
  .icon-btn {
    display: inline-grid;
    place-items: center;
    width: var(--control-md);
    height: var(--control-md);
    padding: 0;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition:
      background-color var(--dur-1) var(--ease-out),
      color var(--dur-1) var(--ease-out),
      transform var(--dur-1) var(--ease-out);
  }
  .sm {
    width: var(--control-sm);
    height: var(--control-sm);
  }
  .icon-btn:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .icon-btn:active {
    transform: scale(0.94);
  }
  .secondary {
    border-color: var(--control-border);
    background: var(--surface-2);
  }
  .icon-btn[aria-pressed='true'],
  .icon-btn[aria-expanded='true'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .icon-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
</style>
