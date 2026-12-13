<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Field from './Field.svelte';
  import Icon from './Icon.svelte';

  /** @type {{ value?: string, label?: string, hint?: string, error?: string|string[], optional?: boolean,
   *           hideLabel?: boolean, id?: string, ref?: HTMLInputElement, class?: string,
   *           leadingIcon?: string, [key: string]: any }} */
  let { value = $bindable(''), label, hint, error, optional, hideLabel, id, ref = $bindable(), class: cls, leadingIcon, ...rest } = $props();
</script>

<Field {label} {hint} {error} {optional} {hideLabel} {id} required={rest.required} class={cls}>
  {#snippet children(f)}
    <div class="wrap" class:has-icon={!!leadingIcon}>
      {#if leadingIcon}<span class="lead"><Icon name={leadingIcon} size={16} /></span>{/if}
      <input class="control" id={f.id} aria-describedby={f.describedby} aria-invalid={f.invalid || undefined} bind:value bind:this={ref} {...rest} />
    </div>
  {/snippet}
</Field>

<style>
  .wrap {
    position: relative;
  }
  .lead {
    position: absolute;
    left: 10px;
    top: 50%;
    translate: 0 -50%;
    display: grid;
    color: var(--text-muted);
    pointer-events: none;
  }
  /* Same specificity as Field's .control padding, and later in the cascade
     for this component, so the icon always has room. */
  .has-icon :global(input.control) {
    padding-left: 32px;
  }
</style>
