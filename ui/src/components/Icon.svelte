<script>
  import { icons } from './icons.js';

  /** @type {{ name: keyof typeof icons, size?: number, label?: string, class?: string }} */
  let { name, size = 18, label, class: cls = '' } = $props();
</script>

<svg
  class="icon {cls}"
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.75"
  stroke-linecap="round"
  stroke-linejoin="round"
  role={label ? 'img' : undefined}
  aria-label={label}
  aria-hidden={label ? undefined : 'true'}
  focusable="false"
>
  {@html icons[name] ?? ''}
</svg>

<style>
  .icon {
    flex: none;
    display: block;
  }
</style>
