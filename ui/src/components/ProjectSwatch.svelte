<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { safeColor } from '../lib/format.js';

  /** A project's colour chip with the first letter of its key. */
  /** @type {{ project: { key: string, color?: string|null }, size?: number }} */
  let { project, size = 20 } = $props();
</script>

<span class="swatch" style:--c={safeColor(project.color, project.key)} style:--size="{size}px" aria-hidden="true">
  {project.key?.[0] ?? '?'}
</span>

<style>
  .swatch {
    display: inline-grid;
    place-items: center;
    flex: none;
    width: var(--size);
    height: var(--size);
    border-radius: calc(var(--size) * 0.28);
    background: color-mix(in srgb, var(--c) 24%, var(--surface));
    color: color-mix(in srgb, var(--c) 55%, var(--text));
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--c) 45%, transparent);
    font-family: var(--font-display);
    font-weight: var(--weight-bold);
    font-size: calc(var(--size) * 0.52);
    line-height: 1;
  }
</style>
