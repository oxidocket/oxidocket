<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Markdown text with a Write / Preview toggle. ⌘/Ctrl+Enter saves, Esc cancels.
  import Button from '../components/Button.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Markdown from './Markdown.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import { writesPaused } from '../state/instance.svelte.js';
  import Avatar from '../components/Avatar.svelte';
  import { insertMention, mentionAtCaret } from '../lib/mentions.js';
  import { suggestMentions } from '../state/mentions.svelte.js';

  let uid = $props.id();

  /** @type {{ value?: string, label: string, placeholder?: string, saveLabel?: string, saving?: boolean,
   *           autofocus?: boolean, minRows?: number, onsave?: (text: string) => void, oncancel?: () => void,
   *           hideActions?: boolean, error?: string, project?: string }}
   * `project` (key) turns on @mention suggestions for people who can see it. */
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
    project = '',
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

  // ---- @mention suggestions -------------------------------------------
  /** @type {{ start: number, query: string, items: any[], active: number }|null} */
  let suggest = $state(null);
  let composing = false;
  let lookup = null;
  let timer = null;
  const listId = `${uid}-mentions`;
  const open = $derived(!!suggest?.items.length);
  // Looked up, and nobody who can see the project matches what was typed.
  const nobody = $derived(!!suggest?.searched && !!suggest.query && !suggest.items.length);
  const NOBODY = 'No one by that name can see this project';

  function closeSuggest() {
    clearTimeout(timer);
    lookup?.abort();
    suggest = null;
  }

  /** Look at the text before the caret: are we typing a mention? */
  function checkMention() {
    if (!project || !area || composing) return;
    const at = mentionAtCaret(value, area.selectionStart);
    if (!at || area.selectionStart !== area.selectionEnd) return closeSuggest();
    if (suggest && suggest.start === at.start && suggest.query === at.query) return;
    suggest = { ...at, items: suggest?.start === at.start ? suggest.items : [], active: 0 };
    clearTimeout(timer);
    timer = setTimeout(async () => {
      lookup?.abort();
      const ctrl = (lookup = new AbortController());
      try {
        const items = await suggestMentions(project, at.query, { signal: ctrl.signal });
        if (suggest?.start === at.start && suggest.query === at.query) suggest = { ...suggest, items, active: 0, searched: true };
      } catch {
        /* aborted or failed: no suggestions */
      }
    }, 120);
  }

  function pick(user) {
    if (!suggest || !area) return;
    const next = insertMention(value, suggest, user.username);
    value = next.value;
    closeSuggest();
    queueMicrotask(() => {
      area?.focus();
      area?.setSelectionRange(next.caret, next.caret);
    });
  }

  function onSuggestKey(e) {
    if (!open || e.isComposing) return false;
    const n = suggest.items.length;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      suggest.active = (suggest.active + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
      return true;
    }
    if ((e.key === 'Enter' && !e.metaKey && !e.ctrlKey) || e.key === 'Tab') {
      e.preventDefault();
      pick(suggest.items[suggest.active]);
      return true;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeSuggest();
      return true;
    }
    return false;
  }

  function onKey(e) {
    if (onSuggestKey(e)) return;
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
    <span class="hint">Markdown supported{project ? ' · @ to mention' : ''}</span>
  </div>
  {#if mode === 'write'}
    <!-- With `project`, the textarea is an @mention combobox (role, aria-expanded,
         aria-activedescendant into the listbox). axe's `aria-allowed-role`
         flags role=combobox on <textarea> (ARIA in HTML lists no roles for
         it); this is a deliberate, recorded exception: a multi-line combobox
         is the pattern that tells screen readers suggestions are available. -->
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
      oninput={checkMention}
      onclick={checkMention}
      onkeyup={(e) => (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') && !open && checkMention()}
      onblur={() => setTimeout(closeSuggest, 150)}
      oncompositionstart={() => (composing = true)}
      oncompositionend={() => ((composing = false), checkMention())}
      role={project ? 'combobox' : undefined}
      aria-expanded={project ? open : undefined}
      aria-haspopup={project ? 'listbox' : undefined}
      aria-autocomplete={project ? 'list' : undefined}
      aria-controls={open ? listId : undefined}
      aria-activedescendant={open ? `${listId}-${suggest.active}` : undefined}
    ></textarea>
    {#if open}
      <ul class="mentions" id={listId} role="listbox" aria-label="People to mention">
        {#each suggest.items as u, i (u.id)}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <li
            id="{listId}-{i}"
            role="option"
            aria-selected={i === suggest.active}
            class:active={i === suggest.active}
            onmousedown={(e) => e.preventDefault()}
            onclick={() => pick(u)}
          >
            <Avatar user={u} size={20} decorative />
            <span class="who">{u.display_name || u.username}</span>
            <span class="handle">@{u.username}</span>
          </li>
        {/each}
      </ul>
    {:else if nobody}
      <p class="mentions none" aria-hidden="true">{NOBODY}</p>
    {/if}
    <span class="visually-hidden" aria-live="polite">{open ? `${suggest.items.length} ${suggest.items.length === 1 ? 'person' : 'people'} to mention. Up and down to choose, Enter to insert.` : nobody ? NOBODY : ''}</span>
  {:else}
    <div class="preview" tabindex="-1">
      <Markdown {project} source={value} empty="Nothing to preview yet." />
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
    position: relative;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface);
    overflow: hidden;
  }
  .editor:has(.mentions) {
    overflow: visible;
  }
  .mentions {
    position: absolute;
    left: var(--space-2);
    right: var(--space-2);
    z-index: var(--z-popover, 50);
    max-width: 360px;
    margin: 0;
    padding: var(--space-1);
    list-style: none;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--surface-raised, var(--surface));
    box-shadow: var(--shadow-3, var(--shadow-1));
  }
  .mentions.none {
    margin: 0;
    padding: var(--space-2) var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .mentions li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .mentions li.active,
  .mentions li:hover {
    background: var(--surface-2);
  }
  .mentions .who {
    font-weight: var(--weight-medium);
  }
  .mentions .handle {
    color: var(--text-muted);
    font-size: var(--text-sm);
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
