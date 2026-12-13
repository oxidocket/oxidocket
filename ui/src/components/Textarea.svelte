<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Field from './Field.svelte';

  /** @type {{ value?: string, label?: string, hint?: string, error?: string|string[], optional?: boolean,
   *           hideLabel?: boolean, id?: string, class?: string, [key: string]: any }} */
  let { value = $bindable(''), label, hint, error, optional, hideLabel, id, class: cls, ...rest } = $props();
</script>

<Field {label} {hint} {error} {optional} {hideLabel} {id} class={cls}>
  {#snippet children(f)}
    <textarea class="control" id={f.id} aria-describedby={f.describedby} aria-invalid={f.invalid || undefined} bind:value {...rest}></textarea>
  {/snippet}
</Field>
