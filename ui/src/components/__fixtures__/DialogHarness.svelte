<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Test harness for Dialog.svelte (see Dialog.svelte.test.js): a single-field
  // dialog without a <form>, or a destructive confirmation.
  import Dialog from '../Dialog.svelte';
  import Button from '../Button.svelte';
  import Input from '../Input.svelte';

  /** @type {{ open?: boolean, mode?: 'field'|'danger', onsave?: (name: string) => void }} */
  let { open = $bindable(false), mode = 'field', onsave } = $props();
  let name = $state('');
</script>

<Dialog bind:open title={mode === 'danger' ? 'Delete OXI-4?' : 'Save as filter'}>
  {#if mode === 'field'}
    <Input label="Name" bind:value={name} />
  {:else}
    <p>This can't be undone.</p>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant={mode === 'danger' ? 'danger' : 'primary'} onclick={() => onsave?.(name)}>{mode === 'danger' ? 'Delete issue' : 'Save filter'}</Button>
  {/snippet}
</Dialog>
