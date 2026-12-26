<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What someone wrote and can't save here any more, or not now: say why, and
  // let them read it, copy it or go on. Shows nothing when there is nothing.
  import { tick, untrack } from 'svelte';
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';
  import { copyText } from '../lib/clipboard.js';
  import { watchDrafts } from '../lib/drafts.js';
  import { confirmAction } from '../state/confirm.svelte.js';

  /** `draft`: its key, for `load` and `clear`; `why` it can't be saved, or `href` or `oncontinue`, how to go on writing.
   * @type {{ draft: string, load: (key: string) => { title: string, body: string } | null, clear: (key: string) => void,
   *          what?: string, of?: string, why?: string, href?: string, oncontinue?: () => void }} */
  let { draft, load, clear, what = 'What you wrote', of = '', why = '', href = '', oncontinue } = $props();
  const goesOn = $derived(!!(href || oncontinue));

  let kept = $state.raw(null);
  // The editor that this replaces hands over its last words as it goes.
  $effect(() => {
    const key = draft;
    let here = true;
    tick().then(() => here && (kept = load(key)));
    // It was on its way when this appeared, and has arrived.
    const stop = watchDrafts(() => untrack(() => kept && !load(key) && (kept = null)));
    return () => ((here = false), stop());
  });
  const title = $derived(kept?.title.trim() ?? '');

  async function discard() {
    const yes = await confirmAction({ title: 'Discard what you wrote?', body: 'It is kept only in this tab, so it will be gone.', confirmLabel: 'Discard', cancelLabel: 'Keep it', danger: true });
    if (!yes) return;
    clear(draft);
    kept = null;
  }
</script>

{#if kept}
  <section class="kept" aria-label={what}>
    <div class="head">
      <Icon name={goesOn ? 'refresh' : 'lock'} size={16} />
      <p role="status">{#if goesOn}You have unsaved changes to {of}.{:else}<strong>{why}</strong> {what} is kept in this tab until you close it.{/if}</p>
      <div class="actions">
      {#if goesOn}<Button size="sm" href={href || undefined} onclick={oncontinue}>Continue editing</Button>{:else}<Button size="sm" icon="copy" onclick={() => copyText([title, kept.body].filter(Boolean).join('\n\n'), 'Copied what you wrote')}>Copy</Button>{/if}
      <Button size="sm" variant="ghost" onclick={discard}>Discard</Button>
      </div>
    </div>
    {#if !goesOn}
      <!-- As it was written: it can be selected and pasted elsewhere. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (it scrolls) -->
      <div class="text" tabindex="0" role="group" aria-label="Your text" dir="auto">
        {#if title}<p class="title">{title}</p>{/if}
        <div class="body">{kept.body}</div>
      </div>
    {/if}
  </section>
{/if}

<style>
  .kept {
    margin: var(--space-6) 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    text-align: start;
    overflow: hidden;
  }
  .head {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-2-5) var(--space-3);
    background: var(--warn-soft);
    color: var(--text);
  }
  .head :global(.icon) {
    flex: none;
  }
  .head p {
    flex: 1;
    min-width: 200px;
    margin: 0;
    font-size: var(--text-sm);
    text-wrap: pretty;
  }
  .actions {
    display: flex;
    gap: var(--space-1);
  }
  .text {
    max-height: 24em;
    overflow: auto;
    padding: var(--space-4);
  }
  .title {
    margin: 0 0 var(--space-3);
    color: var(--text);
    font-weight: var(--weight-semibold);
  }
  .body {
    color: var(--text);
    line-height: 1.6;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
</style>
