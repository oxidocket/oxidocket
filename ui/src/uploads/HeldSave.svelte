<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Saving was asked for, and files are not there yet: why, and what can be
  // done. It stands by the button that saves (RichEditor.svelte, or whoever
  // has a button of their own), and comes into view.
  import Button from '../components/Button.svelte';
  import { inWords } from '../lib/text.js';

  /** `held`: from the editor (`held()`), null while nothing waits.
   * @type {{ held: null | { missing: import('./uploads.svelte.js').Upload[], saveLabel: string, times: number, skip: () => void, stay: () => void } }} */
  let { held } = $props();

  const missing = $derived(held?.missing ?? []);
  const asking = $derived(missing.filter((u) => u.state === 'asking'));
  const busy = $derived(missing.filter((u) => u.isUnderWay));
  const names = (list) => inWords(list.map((u) => u.name));
  const it = (list) => (list.length === 1 ? 'it' : 'them');
  const failed = $derived(missing.filter((u) => !u.isUnderWay && u.state !== 'asking'));
  const reasons = $derived([
    asking.length && `${names(asking)} may say where ${asking.length === 1 ? 'it was' : 'they were'} taken.`,
    failed.length && `${names(failed)} could not be uploaded.`,
    busy.length && `Waiting for ${names(busy)}.`,
  ].filter(Boolean));
  /** The second half of a double click on the button that saves is no answer. */
  const once = (run) => (e) => e.detail < 2 && run();
  // Again when it was asked for again: then it was not seen. At once: a page
  // that is still moving, or that moves for something else, would not get here.
  const show = (node) => {
    requestAnimationFrame(() => node.scrollIntoView?.({ block: 'nearest', behavior: 'instant' }));
  };
</script>

{#if held && missing.length}
  {#key held.times}
    <div class="hold" role="alert" {@attach show}>
      <p>Not saved yet. {reasons.join(' ')}</p>
      <div class="do">
        {#if asking.length}<Button size="sm" onclick={once(() => asking.forEach((u) => u.keepPlace()))}>Upload {it(asking)} as {asking.length === 1 ? 'it is' : 'they are'}</Button>{/if}
        <Button size="sm" onclick={once(held.skip)}>{held.saveLabel} without {it(missing)}</Button>
        <Button size="sm" variant="ghost" onclick={once(held.stay)}>Keep editing</Button>
      </div>
    </div>
  {/key}
{/if}

<style>
  .hold {
    flex: 1 0 100%;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
    padding: var(--space-1-5) var(--space-2) var(--space-1-5) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    font-size: var(--text-sm);
    /* Clear of the edge of the screen, and of what sticks to it. */
    scroll-margin: calc(var(--topbar-height, 0px) + var(--space-3)) 0 var(--space-6);
  }
  p {
    flex: 1 1 180px;
    min-width: 0;
    margin: 0;
    overflow-wrap: anywhere;
    color: var(--accent-soft-text);
  }
  .do {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
  }
</style>
