<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Field from './Field.svelte';

  /** @type {{ value?: any, options: Array<{ value: any, label: string }>, label?: string, hint?: string,
   *           error?: string|string[], optional?: boolean, hideLabel?: boolean, id?: string, class?: string, [key: string]: any }} */
  let { value = $bindable(), options, label, hint, error, optional, hideLabel, id, class: cls, ...rest } = $props();
</script>

<Field {label} {hint} {error} {optional} {hideLabel} {id} class={cls}>
  {#snippet children(f)}
    <div class="wrap">
      <select class="control" id={f.id} aria-describedby={f.describedby} aria-invalid={f.invalid || undefined} bind:value {...rest}>
        {#each options as o (o.value)}
          <option value={o.value}>{o.label}</option>
        {/each}
      </select>
      <svg class="chev" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" /></svg>
    </div>
  {/snippet}
</Field>

<style>
  .wrap {
    position: relative;
  }
  select {
    appearance: none;
    padding-right: var(--space-8) !important;
    cursor: pointer;
  }
  .chev {
    position: absolute;
    right: var(--space-2-5);
    top: 50%;
    translate: 0 -50%;
    pointer-events: none;
    color: var(--text-muted);
  }
</style>
