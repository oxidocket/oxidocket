<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A colour choice: preset swatches plus any custom hex.
  import { colorLabel } from '../../lib/colors.js';
  import { tooltip } from '../../lib/tooltip.js';

  /** @type {{ value?: string, label: string, onchange?: (c: string) => void }} */
  let { value = $bindable('#64748b'), label, onchange } = $props();
  const PRESETS = ['#64748b', '#3b82f6', '#06b6d4', '#22c55e', '#84cc16', '#eab308', '#f97316', '#ef4444', '#ec4899', '#a855f7'];

  function pick(c) {
    value = c;
    onchange?.(c);
  }
</script>

<div class="colors" role="radiogroup" aria-label={label}>
  {#each PRESETS as c (c)}
    <button type="button" role="radio" aria-checked={value === c} aria-label={colorLabel(c)} class="sw" style:--c={c} onclick={() => pick(c)} {@attach tooltip(colorLabel(c))}></button>
  {/each}
  <label class="custom" {@attach tooltip('Custom colour')}>
    <span class="visually-hidden">Custom colour</span>
    <input type="color" {value} onchange={(e) => pick(e.currentTarget.value)} />
  </label>
</div>

<style>
  .colors {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1-5);
  }
  .sw {
    width: 22px;
    height: 22px;
    padding: 0;
    border: 2px solid transparent;
    border-radius: 50%;
    background: var(--c);
    box-shadow: inset 0 0 0 1px rgb(0 0 0 / 0.15);
    cursor: pointer;
  }
  .sw[aria-checked='true'] {
    border-color: var(--surface);
    box-shadow: 0 0 0 2px var(--text);
  }
  .custom input {
    width: 26px;
    height: 26px;
    padding: 0;
    border: 1px dashed var(--control-border);
    border-radius: 50%;
    background: none;
    cursor: pointer;
  }
  .custom input::-webkit-color-swatch-wrapper {
    padding: 3px;
  }
  .custom input::-webkit-color-swatch {
    border: 0;
    border-radius: 50%;
  }
</style>
