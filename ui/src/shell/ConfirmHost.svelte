<script>
  // The app's single confirmation dialog (see state/confirm.svelte.js).
  import Dialog from '../components/Dialog.svelte';
  import Button from '../components/Button.svelte';
  import { answerConfirm, confirmState } from '../state/confirm.svelte.js';

  const req = $derived(confirmState.request);
</script>

<Dialog open={!!req} title={req?.title ?? ''} description={req?.body} size="sm" onclose={() => answerConfirm(false)}>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => answerConfirm(false)}>{req?.cancelLabel}</Button>
    <Button variant={req?.danger ? 'danger' : 'primary'} onclick={() => answerConfirm(true)} autofocus>{req?.confirmLabel}</Button>
  {/snippet}
</Dialog>
