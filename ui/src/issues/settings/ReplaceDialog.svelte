<script>
  // Delete a status or issue type, moving its issues to a replacement.
  import Dialog from '../../components/Dialog.svelte';
  import Button from '../../components/Button.svelte';
  import Select from '../../components/Select.svelte';

  /** @type {{ open?: boolean, noun: string, name: string, options: Array<{ value: string, label: string }>,
   *           busy?: boolean, error?: string, onconfirm: (replacement: string) => void, onclose?: () => void }} */
  let { open = $bindable(false), noun, name, options, busy = false, error = '', onconfirm, onclose } = $props();

  let replacement = $state('');
  $effect(() => {
    if (open) replacement = options[0]?.value ?? '';
  });
</script>

<Dialog bind:open {onclose} title="Delete {noun} “{name}”?" size="sm" description="Issues with this {noun} move to the one you choose. Their history keeps the old name.">
  <Select label="Move its issues to" bind:value={replacement} {options} {error} />
  {#snippet footer()}
    <Button variant="ghost" onclick={() => onclose?.()}>Keep it</Button>
    <Button variant="danger" loading={busy} disabled={!replacement} onclick={() => onconfirm(replacement)}>Delete {noun}</Button>
  {/snippet}
</Dialog>
