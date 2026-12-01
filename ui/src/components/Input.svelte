<script>
  import Field from './Field.svelte';

  /** @type {{ value?: string, label?: string, hint?: string, error?: string|string[], optional?: boolean,
   *           hideLabel?: boolean, id?: string, ref?: HTMLInputElement, class?: string, [key: string]: any }} */
  let { value = $bindable(''), label, hint, error, optional, hideLabel, id, ref = $bindable(), class: cls, ...rest } = $props();
</script>

<Field {label} {hint} {error} {optional} {hideLabel} {id} required={rest.required} class={cls}>
  {#snippet children(f)}
    <input class="control" id={f.id} aria-describedby={f.describedby} aria-invalid={f.invalid || undefined} bind:value bind:this={ref} {...rest} />
  {/snippet}
</Field>
