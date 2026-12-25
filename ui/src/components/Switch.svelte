<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // An on/off switch: a native checkbox (role="switch"), so it is keyboard
  // operable (Space) and announced as on or off.
  /** @type {{ checked?: boolean, disabled?: boolean, describedby?: string, onchange?: (checked: boolean) => void, children: import('svelte').Snippet }} */
  let { checked = $bindable(false), disabled = false, describedby, onchange, children } = $props();
</script>

<label class="switch" class:disabled>
  <input type="checkbox" role="switch" bind:checked {disabled} aria-describedby={describedby} onchange={() => onchange?.(checked)} />
  <span class="track" aria-hidden="true"></span>
  <span>{@render children()}</span>
</label>

<style>
  .switch {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2-5);
    width: fit-content;
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .switch.disabled {
    cursor: not-allowed;
    opacity: 0.6;
  }
  input {
    position: absolute;
    width: 1px;
    height: 1px;
    opacity: 0;
  }
  .track {
    position: relative;
    flex: none;
    width: 36px;
    height: 20px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-full);
    background: var(--surface-3);
    transition: background var(--dur-1) var(--ease-out);
  }
  .track::after {
    content: '';
    position: absolute;
    top: 2px;
    left: 2px;
    width: 14px;
    height: 14px;
    border-radius: var(--radius-full);
    background: var(--text-muted);
    transition: translate var(--dur-1) var(--ease-out);
  }
  input:checked + .track {
    border-color: var(--accent-solid);
    background: var(--accent-solid);
  }
  input:checked + .track::after {
    translate: 16px 0;
    background: var(--on-accent);
  }
  input:focus-visible + .track {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
</style>
