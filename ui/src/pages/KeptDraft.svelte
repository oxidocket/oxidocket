<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What someone wrote and can't save here any more, or not now: say why, and
  // let them read it, copy it or go on. Shows nothing when there is nothing.
  import { tick } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import { copyText } from '../lib/clipboard.js';
  import { clearPageDraft, loadPageDraft } from '../lib/pages/drafts.js';
  import { confirmAction } from '../state/confirm.svelte.js';

  /** `draft`: its key; `why` it can't be saved, or `href`, where to go on.
   * @type {{ draft: string, why?: string, href?: string }} */
  let { draft, why = '', href = '' } = $props();

  let kept = $state.raw(null);
  // The editor that this replaces hands over its last words as it goes.
  $effect(() => {
    const key = draft;
    let here = true;
    tick().then(() => here && (kept = loadPageDraft(key)));
    return () => (here = false);
  });
  const title = $derived(kept?.title.trim() ?? '');

  async function discard() {
    const yes = await confirmAction({ title: 'Discard what you wrote?', body: 'It is kept only in this tab, so it will be gone.', confirmLabel: 'Discard', cancelLabel: 'Keep it', danger: true });
    if (!yes) return;
    clearPageDraft(draft);
    kept = null;
  }
</script>

{#if kept}
  <section class="kept" aria-label="What you wrote">
    <div class="head">
      <Icon name={href ? 'refresh' : 'lock'} size={16} />
      <p role="status">{#if href}You have unsaved changes to this page.{:else}<strong>{why}</strong> What you wrote is kept in this tab until you close it.{/if}</p>
      <div class="actions">
      {#if href}<Button size="sm" {href}>Continue editing</Button>{:else}<Button size="sm" icon="copy" onclick={() => copyText([title, kept.body].filter(Boolean).join('\n\n'), 'Copied what you wrote')}>Copy</Button>{/if}
      <Button size="sm" variant="ghost" onclick={discard}>Discard</Button>
      </div>
    </div>
    {#if !href}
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
