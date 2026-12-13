<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { icons } from './icons.js';

  /** `fallback` is drawn when `name` is unknown (names that come from the API, like issue-type icons). */
  /** @type {{ name: keyof typeof icons | string, fallback?: string, size?: number, label?: string, class?: string }} */
  let { name, fallback = 'dot', size = 18, label, class: cls = '' } = $props();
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
  {@html Object.hasOwn(icons, name) ? icons[name] : (icons[fallback] ?? '')}
</svg>

<style>
  .icon {
    flex: none;
    display: block;
  }
</style>
