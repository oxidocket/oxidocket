<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The address of a link, next to the text it is for.
  import Button from '../components/Button.svelte';
  import IconButton from '../components/IconButton.svelte';
  import { linkAddress, openLink } from './linkAddress.js';

  /** `href`: the link at the caret, if any. `onset('')` removes it.
   * @type {{ href: string, style: string, onset: (href: string) => void, onclose: () => void }} */
  let { href, style, onset, onclose } = $props();
  const uid = $props.id();
  // svelte-ignore state_referenced_locally (the panel opens anew for each link)
  let text = $state(href);
  let bad = $state(false);
  /** @type {HTMLInputElement} */ let input;
  /** @type {HTMLElement} */ let panel;
  $effect(() => input.select());

  function apply() {
    const address = linkAddress(text);
    if (address === null) {
      bad = true;
      input.focus();
    } else onset(address);
  }
  // Not a <form>: the editor may stand inside one (creating an issue).
  function onkeydown(e) {
    if (e.isComposing) return;
    if (e.key === 'Escape') onclose();
    else if (e.key === 'Enter' && e.target === input) apply();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:window onpointerdown={(e) => !panel.contains(e.target) && onclose()} />

<!-- svelte-ignore a11y_no_static_element_interactions, a11y_interactive_supports_focus (keys of the controls inside) -->
<div bind:this={panel} class="link" role="dialog" aria-label={href ? 'Edit link' : 'Add link'} tabindex="-1" {style} {onkeydown}>
  <div class="row">
    <input
      bind:this={input}
      bind:value={text}
      oninput={() => (bad = false)}
      type="text"
      inputmode="url"
      autocapitalize="off"
      autocomplete="off"
      spellcheck="false"
      placeholder="Paste or type an address"
      aria-label="Address"
      aria-invalid={bad || undefined}
      aria-describedby={bad ? `${uid}-bad` : undefined}
    />
    <Button size="sm" variant="primary" onclick={apply}>{href ? 'Update' : 'Add'}</Button>
    {#if href}<IconButton icon="external" size="sm" label="Open in a new tab" onclick={() => openLink(href)} />{/if}
    {#if href}<IconButton icon="trash" size="sm" label="Remove link" onclick={() => onset('')} />{/if}
  </div>
  {#if bad}<p id="{uid}-bad" role="alert">Enter a web address, an email address or a path like /projects.</p>{/if}
</div>

<style>
  .link {
    position: absolute;
    z-index: var(--z-popover);
    width: min(360px, calc(100% - var(--space-4)));
    padding: var(--space-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--overlay);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  input {
    flex: 1;
    min-width: 0;
    height: var(--control-sm);
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    font-size: var(--text-sm);
  }
  input[aria-invalid] {
    border-color: var(--danger);
  }
  p {
    margin: var(--space-1-5) 0 0;
    color: var(--danger);
    font-size: var(--text-sm);
  }
</style>
