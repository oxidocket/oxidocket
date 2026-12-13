<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Pick a file by dropping it here or with the button (a real file input,
  // so keyboards and screen readers work as usual).
  import Icon from '../components/Icon.svelte';
  import { formatBytes } from '../routes/admin/lib/text.js';

  /** @type {{ file: File|null, accept: string, hint: string, disabled?: boolean, onpick: (file: File) => void }} */
  let { file, accept, hint, disabled = false, onpick } = $props();

  let over = $state(false);
  /** @type {HTMLInputElement} */ let input = $state();
  const id = `drop-${Math.random().toString(36).slice(2, 8)}`;

  function drop(e) {
    e.preventDefault();
    over = false;
    const f = e.dataTransfer?.files?.[0];
    if (f && !disabled) onpick(f);
  }
</script>

<div
  class="zone"
  class:over
  class:has={!!file}
  role="group"
  aria-labelledby="{id}-label"
  ondragover={(e) => (e.preventDefault(), (over = !disabled))}
  ondragleave={() => (over = false)}
  ondrop={drop}
>
  <Icon name={file ? 'check-circle' : 'download'} size={22} />
  <div class="text">
    {#if file}
      <p id="{id}-label" class="name mono">{file.name}</p>
      <p class="hint">{formatBytes(file.size)}</p>
    {:else}
      <p id="{id}-label"><strong>Drop the file here</strong> or choose it</p>
      <p class="hint">{hint}</p>
    {/if}
  </div>
  <label class="pick" class:disabled>
    <input bind:this={input} type="file" {accept} {disabled} onchange={() => input.files?.[0] && onpick(input.files[0])} />
    {file ? 'Choose another file' : 'Choose file'}
  </label>
</div>

<style>
  .zone {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-5);
    border: 1.5px dashed var(--border-strong);
    border-radius: var(--radius-lg);
    background: var(--surface);
    transition:
      border-color var(--dur-1) var(--ease-out),
      background var(--dur-1) var(--ease-out);
  }
  .zone.over {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .zone.has {
    border-style: solid;
  }
  .zone > :global(.icon) {
    flex: none;
    color: var(--text-muted);
  }
  .zone.has > :global(.icon) {
    color: var(--accent);
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  .text p {
    margin: 0;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hint {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .pick {
    position: relative;
    display: inline-flex;
    align-items: center;
    height: var(--control-md);
    padding: 0 var(--space-3);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    white-space: nowrap;
    cursor: pointer;
  }
  .pick:focus-within {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .pick.disabled {
    opacity: 0.5;
    cursor: default;
  }
  .pick input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: inherit;
  }
  @media (max-width: 560px) {
    .zone {
      flex-wrap: wrap;
    }
  }
</style>
