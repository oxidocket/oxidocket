<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One of a few, each with a line that explains it: radio buttons as cards.
  /** @type {{ name: string, items: { id: string, label: string, body?: string }[], value: string, onchange: (id: string) => void,
   *           labelledby: string, errorId?: string, disabled?: boolean }} */
  let { name, items, value, onchange, labelledby, errorId, disabled = false } = $props();
</script>

<div class="choices" class:four={items.length === 4} role="radiogroup" aria-labelledby={labelledby} aria-invalid={errorId ? true : undefined} aria-describedby={errorId}>
  {#each items as c (c.id)}
    <label class="choice" class:on={value === c.id}>
      <input type="radio" {name} value={c.id} checked={value === c.id} {disabled} onchange={() => onchange(c.id)} />
      <span class="c-label">{c.label}</span>
      {#if c.body}<span class="c-body">{c.body}</span>{/if}
    </label>
  {/each}
</div>

<style>
  .choices {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(190px, 1fr));
    gap: var(--space-2);
  }
  .choices.four {
    grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
  }
  .choice {
    position: relative;
    display: grid;
    align-content: start;
    gap: 2px;
    padding: var(--space-2-5) var(--space-3) var(--space-2-5) var(--space-8);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--surface);
    cursor: pointer;
    transition:
      border-color var(--dur-1) var(--ease-out),
      background-color var(--dur-1) var(--ease-out);
  }
  .choice:hover {
    border-color: var(--control-border);
  }
  .choice input {
    position: absolute;
    left: var(--space-3);
    top: calc(var(--space-2-5) + 3px);
    margin: 0;
    accent-color: var(--accent-solid);
  }
  .choice.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .choice:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .c-label {
    font-weight: var(--weight-semibold);
  }
  .c-body {
    color: var(--text-muted);
    font-size: var(--text-sm);
    line-height: 1.4;
  }
  .choice.on .c-body {
    color: var(--text);
  }
</style>
