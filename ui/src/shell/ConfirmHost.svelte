<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The app's single confirmation dialog (see state/confirm.svelte.js).
  import Dialog from '../components/Dialog.svelte';
  import Button from '../components/Button.svelte';
  import { answerConfirm, confirmState } from '../state/confirm.svelte.js';

  const req = $derived(confirmState.request);
</script>

<Dialog open={!!req} title={req?.title ?? ''} description={req?.body} size="sm" returnFocus={() => confirmState.returnFocus?.()} onclose={() => answerConfirm(false)}>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => answerConfirm(false)}>{req?.cancelLabel}</Button>
    <!-- Focus starts on the confirm action, except for destructive ones (then Cancel, so Enter can't destroy). -->
    <Button variant={req?.danger ? 'danger' : 'primary'} onclick={() => answerConfirm(true)} data-autofocus={req?.danger ? undefined : ''}>{req?.confirmLabel}</Button>
  {/snippet}
</Dialog>
