<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A colour choice as a row of swatches (radio buttons: arrow keys move
  // between them). `value` is a colour from `colors`, or '' for none chosen.
  import { colorLabel } from '../lib/colors.js';
  import { PROJECT_COLORS } from '../lib/projects.js';

  /** @type {{ value?: string, name: string, legend: string, hideLegend?: boolean, colors?: string[], columns?: number, onchange?: (c: string) => void }} */
  let { value = $bindable(''), name, legend, hideLegend = false, colors = PROJECT_COLORS, columns = 4, onchange } = $props();
</script>

<fieldset>
  <legend class:visually-hidden={hideLegend}>{legend}</legend>
  <div class="swatches" style:--columns={columns}>
    {#each colors as c (c)}
      <label class="swatch" style:--c={c}>
        <input type="radio" {name} value={c} bind:group={value} aria-label={colorLabel(c)} onchange={() => onchange?.(c)} />
      </label>
    {/each}
  </div>
</fieldset>

<style>
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
  }
  legend {
    padding: 0;
    margin-bottom: var(--space-1-5);
    font-weight: var(--weight-medium);
    font-size: var(--text-sm);
  }
  .swatches {
    display: grid;
    grid-template-columns: repeat(var(--columns), 24px);
    gap: 6px;
  }
  .swatch {
    position: relative;
    width: 24px;
    height: 24px;
    border-radius: 7px;
    background: var(--c);
    cursor: pointer;
    transition: transform var(--dur-1) var(--ease-out);
  }
  .swatch:hover {
    transform: scale(1.08);
  }
  .swatch input {
    position: absolute;
    inset: 0;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .swatch:has(input:checked) {
    box-shadow:
      0 0 0 2px var(--overlay),
      0 0 0 4px var(--c);
  }
  .swatch:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 4px;
  }
</style>
