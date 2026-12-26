<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One line to fill in, next to what it is for: an address, a description, a name.
  import Button from '../components/Button.svelte';
  import IconButton from '../components/IconButton.svelte';

  /** `children`: more buttons. `read` makes of what was typed what `onset` gets, or null if it cannot be: then `problem` is said.
   * @type {{ title: string, label: string, value: string, action: string, style: string, placeholder?: string, hint?: string, problem?: string,
   *          remove?: string, address?: boolean, read?: (text: string) => string|null, children?: import('svelte').Snippet, onset: (value: string) => void, onclose: () => void }} */
  let { title, label, value, action, style, placeholder = '', hint = '', problem = '', remove = '', address = false, read = (text) => text.trim(), children, onset, onclose } = $props();
  const uid = $props.id();
  // svelte-ignore state_referenced_locally (the panel opens anew each time)
  let text = $state(value);
  let bad = $state(false);
  /** @type {HTMLInputElement} */ let input;
  /** @type {HTMLElement} */ let panel;
  $effect(() => input.select());

  function apply() {
    const result = read(text);
    if (result === null) {
      bad = true;
      input.focus();
    } else onset(result);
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
  const kind = $derived(address ? { inputmode: 'url', autocapitalize: 'off', spellcheck: 'false' } : { spellcheck: 'true' });
</script>

<svelte:window onpointerdown={(e) => !panel.contains(e.target) && onclose()} />

<!-- svelte-ignore a11y_no_static_element_interactions, a11y_interactive_supports_focus (keys of the controls inside) -->
<div bind:this={panel} class="panel" role="dialog" aria-label={title} tabindex="-1" {style} {onkeydown}>
  <div class="row">
    <input
      bind:this={input}
      bind:value={text}
      oninput={() => (bad = false)}
      type="text"
      autocomplete="off"
      {...kind}
      {placeholder}
      aria-label={label}
      aria-invalid={bad || undefined}
      aria-describedby={bad || hint ? `${uid}-about` : undefined}
    />
    <Button size="sm" variant="primary" onclick={apply}>{action}</Button>
    {@render children?.()}
    {#if remove}<IconButton icon="trash" size="sm" label={remove} onclick={() => onset('')} />{/if}
  </div>
  {#if bad}<p class="bad" id="{uid}-about" role="alert">{problem}</p>{:else if hint}<p id="{uid}-about">{hint}</p>{/if}
</div>

<style>
  .panel {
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
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .bad {
    color: var(--danger);
  }
</style>
