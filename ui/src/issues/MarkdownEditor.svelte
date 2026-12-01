<script>
  // Markdown text with a Write / Preview toggle. ⌘/Ctrl+Enter saves, Esc cancels.
  import Button from '../components/Button.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Markdown from './Markdown.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import { writesPaused } from '../state/instance.svelte.js';

  let uid = $props.id();

  /** @type {{ value?: string, label: string, placeholder?: string, saveLabel?: string, saving?: boolean,
   *           autofocus?: boolean, minRows?: number, onsave?: (text: string) => void, oncancel?: () => void,
   *           hideActions?: boolean, error?: string }} */
  let {
    value = $bindable(''),
    label,
    placeholder = 'Add details in Markdown…',
    saveLabel = 'Save',
    saving = false,
    autofocus = false,
    minRows = 6,
    onsave,
    oncancel,
    hideActions = false,
    error = '',
  } = $props();

  let mode = $state('write');
  /** @type {HTMLTextAreaElement} */ let area = $state();

  $effect(() => {
    if (autofocus && area) {
      area.focus();
      area.setSelectionRange(area.value.length, area.value.length);
    }
  });

  // Grow with the text, up to a comfortable height.
  $effect(() => {
    value;
    if (!area) return;
    area.style.height = 'auto';
    area.style.height = `${Math.min(area.scrollHeight + 2, 560)}px`;
  });

  function onKey(e) {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      if (!writesPaused()) onsave?.(value);
    } else if (e.key === 'Escape' && oncancel) {
      e.preventDefault();
      e.stopPropagation();
      oncancel();
    }
  }
</script>

<div class="editor" class:invalid={!!error} role="group" aria-label={label}>
  <div class="bar">
    <div class="modes" role="group" aria-label="Editor mode">
      <button type="button" class:on={mode === 'write'} aria-pressed={mode === 'write'} onclick={() => ((mode = 'write'), queueMicrotask(() => area?.focus()))}>Write</button>
      <button type="button" class:on={mode === 'preview'} aria-pressed={mode === 'preview'} onclick={() => (mode = 'preview')}>Preview</button>
    </div>
    <span class="hint">Markdown supported</span>
  </div>
  {#if mode === 'write'}
    <textarea
      bind:this={area}
      bind:value
      id="{uid}-text"
      aria-label={label}
      aria-invalid={!!error || undefined}
      aria-describedby={error ? `${uid}-err` : undefined}
      rows={minRows}
      {placeholder}
      onkeydown={onKey}
    ></textarea>
  {:else}
    <div class="preview" tabindex="-1">
      <Markdown source={value} empty="Nothing to preview yet." />
    </div>
  {/if}
  {#if error}<p class="error" id="{uid}-err" role="alert">{error}</p>{/if}
  {#if !hideActions}
    <div class="actions">
      {#if writesPaused()}<PausedNote />{:else}<span class="keys"><Kbd keys="mod+enter" subtle /> to {saveLabel.toLowerCase()}</span>{/if}
      {#if oncancel}<Button size="sm" variant="ghost" onclick={oncancel}>Cancel</Button>{/if}
      <Button size="sm" variant="primary" loading={saving} disabled={writesPaused()} onclick={() => onsave?.(value)}>{saveLabel}</Button>
    </div>
  {/if}
</div>

<style>
  .editor {
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface);
    overflow: hidden;
  }
  .editor:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .editor.invalid {
    border-color: var(--danger);
  }
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-1);
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
  }
  .modes {
    display: inline-flex;
    gap: 2px;
  }
  .modes button {
    height: 26px;
    padding: 0 var(--space-2-5);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .modes button.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-1);
  }
  .hint {
    padding-right: var(--space-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  textarea {
    display: block;
    width: 100%;
    min-height: 96px;
    padding: var(--space-3);
    border: 0;
    resize: vertical;
    background: transparent;
    line-height: 1.6;
  }
  textarea:focus-visible {
    outline: none;
  }
  .preview {
    min-height: 96px;
    padding: var(--space-3);
  }
  .error {
    padding: 0 var(--space-3) var(--space-2);
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: var(--space-2);
    border-top: 1px solid var(--border);
  }
  .keys {
    margin-right: auto;
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
</style>
