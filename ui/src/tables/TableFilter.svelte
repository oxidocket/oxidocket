<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Which rows of a table to show, by one of its columns: picked from its
  // values when there are few, typed when there are many.
  import { onMount } from 'svelte';
  import Input from '../components/Input.svelte';
  import { place, viewport } from '../lib/position.js';

  /** @type {{ name: string, kind: import('../lib/tableSort.js').Kind, values: Array<{ value: string, count: number }>|null,
   *           chosen: import('./readerTable.js').Filter|null, anchor: HTMLElement,
   *           onchange: (filter: import('./readerTable.js').Filter|null) => void, onclose: (returnFocus: boolean) => void }} */
  let { name, kind, values, chosen, anchor, onchange, onclose } = $props();

  const uid = $props.id();
  // The filter belongs to this popover while it is open.
  // svelte-ignore state_referenced_locally
  let picked = $state(chosen && 'values' in chosen ? chosen.values : []);
  // svelte-ignore state_referenced_locally
  let text = $state(chosen && 'text' in chosen ? chosen.text : '');
  const isOn = $derived(picked.length > 0 || !!text.trim());
  const hint = $derived({ number: 'Or compare: > 100', date: 'Or compare: >= 2026-01-31' }[kind]);

  /** @type {HTMLElement} */ let panel;
  let spot = $state({ top: 0, left: 0 });
  // The text can be drawn again under an open panel: it goes to where its button is now.
  const stand = () => (spot = place(anchor.getBoundingClientRect(), { width: panel.offsetWidth, height: panel.offsetHeight }, 'bottom-end', viewport()));
  onMount(() => {
    // The top layer escapes every box that would cut it off.
    panel.showPopover?.();
    panel.querySelector('input')?.focus({ preventScroll: true });
  });

  $effect(() => void stand());

  let closed = false;
  function close(returnFocus) {
    // Giving the focus back takes it from here, which is no second reason to close.
    if (closed) return;
    closed = true;
    onclose(returnFocus);
  }

  const send = () => onchange(picked.length ? { values: picked } : text.trim() ? { text } : null);
  function clear() {
    picked = [];
    text = '';
    send();
    panel.querySelector('input')?.focus();
  }
  function onkeydown(e) {
    if (e.key !== 'Escape' && !(e.key === 'Enter' && e.target.type === 'text')) return;
    e.preventDefault();
    e.stopPropagation();
    close(true);
  }
  function onfocusout(e) {
    // To the next control: the panel is done. (A click elsewhere has its own way.)
    if (!closed && e.relatedTarget && !panel.contains(e.relatedTarget) && e.relatedTarget !== anchor) close(false);
  }
  function onpointerdown(e) {
    if (!closed && !panel.contains(e.target) && !anchor.contains(e.target)) close(false);
  }
</script>

<svelte:window {onpointerdown} onresize={stand} onscrollcapture={(e) => !panel?.contains(e.target) && stand()} />

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Escape closes it from any of its controls) -->
<div bind:this={panel} class="panel" role="dialog" aria-labelledby="{uid}-name" popover="manual" tabindex="-1" style:top="{spot.top}px" style:left="{spot.left}px" {onkeydown} {onfocusout}>
  <div class="head">
    <span id="{uid}-name" class="name">Filter by {name}</span>
    <button type="button" class="clear" disabled={!isOn} onclick={clear}>Clear</button>
  </div>
  {#if values}
    <ul>
      {#each values as { value, count } (value)}
        <li>
          <label>
            <input type="checkbox" value={value} bind:group={picked} onchange={send} />
            <span class="value" class:empty={!value}>{value || 'Empty'}</span>
            <span class="count">{count}</span>
          </label>
        </li>
      {/each}
    </ul>
  {:else}
    <Input type="text" bind:value={text} oninput={send} label="Contains" hideLabel {hint} placeholder="Contains…" autocomplete="off" spellcheck="false" />
  {/if}
</div>

<style>
  .panel {
    position: fixed;
    inset: auto;
    margin: 0;
    width: 248px;
    max-width: calc(100vw - 16px);
    padding: var(--space-2);
    color: var(--text);
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
    font-size: var(--text-md);
    font-weight: var(--weight-regular, 400);
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-sm);
    padding: 0 0 var(--space-1) var(--space-2);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--text-muted);
  }
  .clear {
    height: 24px;
    padding: 0 var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--accent);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .clear:hover {
    background: var(--surface-3);
  }
  .clear:disabled {
    visibility: hidden;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    max-height: min(340px, 50vh);
    overflow-y: auto;
  }
  label {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 32px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  label:hover {
    background: var(--surface-3);
  }
  input[type='checkbox'] {
    flex: none;
    width: 14px;
    height: 14px;
    margin: 0;
    accent-color: var(--accent-solid);
  }
  .value {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .empty {
    color: var(--text-muted);
    font-style: italic;
  }
  .count {
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
</style>
