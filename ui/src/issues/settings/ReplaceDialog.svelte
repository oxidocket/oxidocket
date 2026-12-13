<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Delete a status or issue type, moving its issues to a replacement.
  import Dialog from '../../components/Dialog.svelte';
  import Button from '../../components/Button.svelte';
  import Select from '../../components/Select.svelte';

  /** @type {{ open?: boolean, noun: string, name: string, options: Array<{ value: string, label: string }>,
   *           busy?: boolean, error?: string, onconfirm: (replacement: string) => void, onclose?: () => void,
   *           count?: string|null, defaultValue?: string, warning?: string }} */
  let { open = $bindable(false), noun, name, options, busy = false, error = '', onconfirm, onclose, count = null, defaultValue = '', warning = '' } = $props();

  let replacement = $state('');
  $effect(() => {
    if (open) replacement = defaultValue || options[0]?.value || '';
  });
</script>

<Dialog bind:open {onclose} title="Delete {noun} “{name}”?" size="sm">
  <p class="what">
    {#if count === null}Checking how many issues use it…{:else if count === '0'}No issues use it.{:else}<strong>{count} {count === '1' ? 'issue' : 'issues'}</strong> will move to the {noun} you choose. Their history keeps the old name.{/if}
  </p>
  {#if warning}<p class="warning" role="alert">{warning}</p>{/if}
  <Select label="Move its issues to" bind:value={replacement} {options} {error} />
  {#snippet footer()}
    <Button variant="ghost" onclick={() => onclose?.()}>Keep it</Button>
    <Button variant="danger" loading={busy} disabled={!replacement} onclick={() => onconfirm(replacement)}>Delete {noun}</Button>
  {/snippet}
</Dialog>

<style>
  .what {
    margin-bottom: var(--space-3);
    color: var(--text-muted);
  }
  .warning {
    margin-bottom: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    color: var(--text);
  }
</style>
