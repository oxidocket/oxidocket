<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // "New password" + strength meter + "Confirm" (unless `confirmField` is
  // false), with the server's minimum in the hint. Shared by settings,
  // sign-up, the forced change at sign-in and admin password resets.
  import Input from './Input.svelte';
  import { strengthOf, STRENGTH_LABELS } from '../lib/password.js';

  /** @type {{ value?: string, confirm?: string, min: number, errors?: Record<string, string[]>,
   *           label?: string, confirmField?: boolean, autofocus?: boolean }} */
  let { value = $bindable(''), confirm = $bindable(''), min, errors = {}, label = 'New password', confirmField = true, autofocus = false } = $props();

  const strength = $derived(strengthOf(value, min));
</script>

<div class="np">
  <div>
    <Input {label} type="password" bind:value error={errors.new_password ?? errors.password} autocomplete="new-password" hint="At least {min} characters. A passphrase works well." {autofocus} />
    {#if value}
      <div class="strength" data-level={strength} aria-live="polite">
        <div class="bars" aria-hidden="true">{#each { length: 4 } as _, i}<span class:on={i < strength}></span>{/each}</div>
        <span>{STRENGTH_LABELS[strength] || 'Too short'}</span>
      </div>
    {/if}
  </div>
  {#if confirmField}
    <Input label="Confirm {label.toLowerCase()}" type="password" bind:value={confirm} error={errors.confirm} autocomplete="new-password" />
  {/if}
</div>

<style>
  /* Side by side where there is room (settings), stacked in narrow cards. */
  .np {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    align-items: start;
    gap: var(--space-4);
  }
  .strength {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .bars {
    display: flex;
    gap: 3px;
  }
  .bars span {
    width: 22px;
    height: 4px;
    border-radius: 2px;
    background: var(--surface-3);
    transition: background-color var(--dur-2) var(--ease-out);
  }
  [data-level='1'] .on {
    background: var(--danger);
  }
  [data-level='2'] .on {
    background: var(--warn);
  }
  [data-level='3'] .on,
  [data-level='4'] .on {
    background: var(--accent);
  }
</style>
