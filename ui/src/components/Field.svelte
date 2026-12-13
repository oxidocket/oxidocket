<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Label + control + hint + error wiring shared by Input, Textarea and Select.
  let uid = $props.id();

  /**
   * @type {{ label?: string, hint?: string, error?: string|string[], id?: string, required?: boolean,
   *          optional?: boolean, hideLabel?: boolean, class?: string,
   *          children: import('svelte').Snippet<[{ id: string, describedby: string|undefined, invalid: boolean }]> }}
   */
  let { label, hint, error, id = `f-${uid}`, required = false, optional = false, hideLabel = false, class: cls = '', children } = $props();

  // The API phrases field errors as fragments ("is already in use"); make
  // them sentences that name the field.
  const sentence = (m) => (label && /^[a-z]/.test(m) ? `${label} ${m}${/[.!?]$/.test(m) ? '' : '.'}` : m);
  const message = $derived((Array.isArray(error) ? error : error ? [error] : []).map(sentence).join(' '));
  const describedby = $derived([hint && `${id}-hint`, message && `${id}-err`].filter(Boolean).join(' ') || undefined);
</script>

<div class="field {cls}" class:invalid={!!message}>
  {#if label}
    <label for={id} class:visually-hidden={hideLabel}>
      {label}
      {#if optional}<span class="opt">optional</span>{/if}
    </label>
  {/if}
  {@render children({ id, describedby, invalid: !!message })}
  {#if message}
    <p class="error" id="{id}-err" role="alert">{message}</p>
  {:else if hint}
    <p class="hint" id="{id}-hint">{hint}</p>
  {/if}
</div>

<style>
  .field {
    display: grid;
    align-content: start;
    gap: var(--space-1-5);
    min-width: 0;
  }
  label {
    font-weight: var(--weight-medium);
    font-size: var(--text-sm);
    color: var(--text);
  }
  .opt {
    color: var(--text-muted);
    font-weight: var(--weight-regular);
    margin-left: var(--space-1);
  }
  .hint,
  .error {
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .error {
    color: var(--danger);
  }

  /* Shared control styling for the wrapped input/select/textarea. */
  .field :global(.control) {
    width: 100%;
    min-height: var(--control-md);
    padding: 0 var(--space-3);
    background: var(--surface-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    color: var(--text);
    transition:
      border-color var(--dur-1) var(--ease-out),
      box-shadow var(--dur-2) var(--ease-out),
      background-color var(--dur-1) var(--ease-out);
  }
  .field :global(textarea.control) {
    padding: var(--space-2) var(--space-3);
    min-height: 88px;
    resize: vertical;
    line-height: var(--leading-normal);
  }
  .field :global(.control:hover) {
    border-color: var(--text-muted);
  }
  .field :global(.control:focus-visible) {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 28%, transparent);
    background: var(--surface);
  }
  .invalid :global(.control) {
    border-color: var(--danger);
  }
  .invalid :global(.control:focus-visible) {
    border-color: var(--danger);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--danger) 28%, transparent);
  }
  .field :global(.control:disabled) {
    opacity: 0.6;
    cursor: not-allowed;
  }
</style>
