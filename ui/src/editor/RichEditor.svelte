<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Markdown, edited as it will read or as source. `value` is always Markdown,
  // and text nobody touched stays as it was. ⌘/Ctrl+Enter saves, Esc cancels.
  //
  // The rich engine is large, so it is loaded when it is needed. Until then an
  // empty editor is a plain text field you can type in, and one with text
  // shows the reading view and keeps what you type.
  import { onDestroy, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import Markdown from '../issues/Markdown.svelte';
  import { isHeavy } from '../lib/denseText.js';
  import { mentionNames } from '../lib/mentions.js';
  import { typedText } from '../lib/typeahead.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { mentionResolver, requestMentions } from '../state/mentions.svelte.js';
  import { session } from '../state/session.svelte.js';
  import LinkPanel from './LinkPanel.svelte';
    import { rememberMode, rememberedMode } from './mode.js';
  import SourceArea from './SourceArea.svelte';
  import { Suggest } from './suggest.svelte.js';
  import SuggestList from './SuggestList.svelte';
  import Toolbar from './Toolbar.svelte';

  const uid = $props.id();

  /** @type {{ value?: string, label: string, placeholder?: string, saveLabel?: string, saving?: boolean,
   *           autofocus?: boolean, minRows?: number, onsave?: (text: string) => void, oncancel?: () => void,
   *           hideActions?: boolean, error?: string, project?: string, ondraft?: (text: string) => void }}
   * `project` (key) turns on @mention suggestions for people who can see it.
   * `ondraft` gets each text as it is written, at once: on the way out, the effects of a
   * parent no longer run, so a draft kept by one would lack the last words. */
  let {
    value = $bindable(''),
    label,
    placeholder = 'Add details…',
    saveLabel = 'Save',
    saving = false,
    autofocus = false,
    minRows = 6,
    onsave,
    oncancel,
    hideActions = false,
    error = '',
    ondraft,
    project = '',
  } = $props();

  let mode = $state(rememberedMode());
  /** The rich surface (rich.js): 'idle' until wanted; 'failed' to load, or the text is too 'heavy' for it.
   * @type {'idle'|'loading'|'ready'|'failed'|'heavy'} */
  let phase = $state('idle');
  let rich = $state.raw(null);
  /** @type {HTMLElement} */ let editor;
  /** @type {HTMLElement} */ let holder = $state();
  let source = $state();
  let toolbar = $state();
  let width = $state(800);

  const NOTHING_ON = { on: {}, style: 'text', href: '', inTable: false, order: () => null, empty: true };
  let format = $state.raw(NOTHING_ON);
  let linking = $state(false);
  /** Where a popover for the caret stands. */
  let spot = $state('');

  // What to do once the rich surface is there.
  let wantsFocus = untrack(() => autofocus);
  let typedAhead = '';
  let pendingAction = '';

  // An empty editor nobody has turned to yet stays a plain field.
  let startsPlain = $state(untrack(() => !value));
  let tried = $state(false);
  const unavailable = $derived({ failed: 'The rich editor could not be loaded. This is the Markdown text.', heavy: `This text is ${tried ? 'still ' : ''}too large for the rich editor. This is the Markdown text.` }[phase]);
  const plain = $derived(mode === 'source' || !!unavailable || (phase !== 'ready' && startsPlain));

  let fromMenu = false;
  const suggest = new Suggest({
    id: `${uid}-suggest`,
    project: () => project,
    onpick: (picked, { length }) => rich.replaceBeforeCaret(length, picked),
    // The menu wrote the sign, not you.
    onclose: ({ query, length }) => fromMenu && !query && rich.replaceBeforeCaret(length),
  });

  const field = $derived({
    'aria-label': label,
    'aria-invalid': error ? 'true' : undefined,
    'aria-describedby': error ? `${uid}-err` : undefined,
  });
  const defined = (attrs) => Object.fromEntries(Object.entries(attrs).filter(([, v]) => v !== undefined && v !== false).map(([k, v]) => [k, String(v)]));
  const attributes = () =>
    defined({
      id: `${uid}-text`,
      class: 'markdown',
      ...field,
      role: 'combobox',
      'aria-expanded': String(suggest.open),
      ...suggest.aria,
    });

  // ---- value ------------------------------------------------------------
  // Writing Markdown takes longer the longer the text: wait for a pause in
  // the typing, and never leave (save, blur, unmount) without writing.
  let shown = untrack(() => value);
  let timer = null;
  let cost = 0;
  function changed() {
    clearTimeout(timer);
    timer = setTimeout(flush, Math.max(150, 4 * cost));
  }
  /** Bring `value` up to date with the rich surface. */
  export function flush() {
    // Typed while the rich surface is still loading.
    if (typedAhead && !rich) {
      const typed = typedAhead;
      typedAhead = '';
      write(value.replace(/\n+$/, '') + typed);
    }
    rich?.settle();
    if (timer === null || !rich) return;
    clearTimeout(timer);
    timer = null;
    const start = performance.now();
    const text = rich.getMarkdown();
    cost = performance.now() - start;
    write(text);
  }
  function write(text) {
    shown = text;
    if (text === value) return;
    value = text;
    ondraft?.(text);
  }
  // Another text from outside: a draft, or an empty field after posting.
  $effect(() => {
    if (!rich || value === shown) return;
    shown = value;
    if (!isHeavy(value)) return rich.setMarkdown(value);
    unload();
    phase = 'heavy';
  });

  // ---- the rich surface ----------------------------------------------------
  const RICH = 'rich';
  $effect(() => {
    // Once it is source, it stays so while someone types, until they ask.
    if (mode === RICH && holder && (value || wantsFocus) && !untrack(() => unavailable)) load();
  });

  async function load() {
    const root = untrack(() => holder);
    if (!root || untrack(() => phase === 'loading' || phase === 'ready')) return;
    if (isHeavy(value)) {
      tried = phase === 'heavy';
      return standBack('heavy');
    }
    tried = false;
    phase = 'loading';
    try {
      const { mountRich } = await import('./rich.js');
      if (mode !== RICH || holder !== root) return;
      const text = value;
      const surface = await mountRich({
        root,
        value: text,
        attributes,
        remoteImages: () => session.prefs.remote_images === true,
        lookup: mentionResolver(project),
        onkey,
        onchange: changed,
        onselect: selected,
      });
      if (mode !== RICH || holder !== root) return void surface.destroy();
      // Not in the middle of a word being composed, or of picking something.
      await source?.settled();
      if (mode !== RICH || holder !== root) return void surface.destroy();
      const focused = wantsFocus || editor.contains(document.activeElement);
      const caret = source?.caret();
      shown = text;
      rich = surface;
      if (value !== text) surface.setMarkdown((shown = value));
      phase = 'ready';
      queueMicrotask(() => arrive(focused, caret));
    } catch (e) {
      console.warn('The rich editor could not be loaded', e);
      if (holder !== root) return;
      standBack('failed');
    }
  }

  /** Edit the text as source instead. */
  function standBack(why) {
    phase = why;
    const typed = typedAhead;
    typedAhead = pendingAction = '';
    queueMicrotask(() => {
      if (wantsFocus || typed) source?.focus();
      if (typed) source?.insertText(typed);
      wantsFocus = false;
    });
  }

  function arrive(focused, caret) {
    if (!rich) return;
    if (focused) rich.focus(caret === 0 && value ? 'start' : 'end');
    if (typedAhead) rich.insertText(typedAhead);
    const action = pendingAction;
    wantsFocus = false;
    typedAhead = pendingAction = '';
    if (action) act(action);
  }

  function unload() {
    flush();
    typedAhead = pendingAction = '';
    clearTimeout(timer);
    timer = null;
    suggest.close();
    rich?.destroy();
    rich = null;
    linking = false;
    format = NOTHING_ON;
    phase = 'idle';
  }
  onDestroy(unload);

  function selected(next) {
    format = next;
    lookForPicks();
  }
  function lookForPicks() {
    if (!rich || rich.composing) return;
    suggest.check(rich.focused ? rich.textBeforeCaret() : null);
    if (suggest.current) placeList();
    else fromMenu = false;
  }
  const placeList = () => (spot = besideCaret(suggest.current.source.id === 'people' ? 240 : 440));
  /** Under the caret, and inside the editor on both sides, also when its width changes. */
  function besideCaret(room) {
    const caret = rich.caretRect();
    const box = editor.getBoundingClientRect();
    return `left: max(8px, min(${caret.left - box.left}px, 100% - ${room + 8}px)); top: ${caret.bottom - box.top + 6}px`;
  }

  // What the field says about itself, and who is a chip, change without typing.
  $effect(() => {
    void [field, suggest.open, suggest.current?.active, project];
    rich?.refreshAttributes();
  });
  const names = $derived(project ? mentionNames(value) : []);
  $effect(() => requestMentions(project, names));
  const found = $derived(names.filter((n) => mentionResolver(project)(n)).join());
  $effect(() => {
    void found;
    rich?.refreshLooks();
  });

  // ---- actions ----------------------------------------------------------
  function act(id) {
    if (!rich) {
      pendingAction = id;
      wantsFocus = true;
      return load();
    }
    // As if typed: the list opens by itself.
    if (id === 'page') {
      rich.focus('here');
      rich.insertText('[[');
      fromMenu = true;
      return;
    }
    if (id !== 'link') return rich.run(id);
    spot = besideCaret(360);
    linking = true;
  }

  function switchMode() {
    if (mode === RICH) {
      unload();
      mode = 'source';
    } else {
      phase = 'idle';
      startsPlain = !value;
      mode = RICH;
    }
    rememberMode(mode);
    wantsFocus = true;
    if (mode === 'source') queueMicrotask(() => source?.focus());
  }

  function cancel() {
    flush();
    oncancel();
  }

  function save() {
    flush();
    onsave?.(value);
  }

  function onkey(e) {
    if (suggest.key(e)) return true;
    if (e.isComposing) return false;
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      flush();
      if (!writesPaused()) save();
    } else if (e.key === 'Escape') {
      if (!oncancel) return flush(), false;
      e.preventDefault();
      e.stopPropagation();
      cancel();
    } else if (e.key === 'F10' && e.altKey) {
      e.preventDefault();
      toolbar?.focus();
    } else return false;
    return true;
  }

  /** Keys while the reading view stands in for the rich surface. */
  function keepTyping(e) {
    if (onkey(e)) return;
    const text = typedText(e);
    if (text === null) return;
    // Not for the page's shortcuts either.
    e.preventDefault();
    e.stopPropagation();
    typedAhead += text;
  }

  /** Focus the text, with the caret at the end. */
  export function focus() {
    if (rich) rich.focus();
    else if (plain) source?.focus();
    else wantsFocus = true;
  }
  /** Insert text at the caret as if typed. */
  export function insertText(text) {
    if (rich) rich.insertText(text);
    else if (plain) source?.insertText(text);
    else typedAhead += text;
  }

  $effect(() => {
    if (untrack(() => autofocus && plain)) source?.focus();
  });
  /** @param {HTMLElement} node */
  const standIn = (node) => {
    if (untrack(() => wantsFocus)) node.focus();
  };
</script>

<svelte:window onpagehide={flush} />

<div
  bind:this={editor}
  bind:clientWidth={width}
  class="editor"
  class:invalid={!!error}
  role="group"
  aria-label={label}
  style:--rows={minRows}
  onfocusin={() => mode === RICH && phase === 'idle' && load()}
  onpointerenter={() => mode === RICH && phase === 'idle' && import('./rich.js').catch(() => {})}
>
  <div class="bar">
    {#if mode === RICH && !unavailable}
      <Toolbar bind:this={toolbar} {format} narrow={width < 520} controls="{uid}-text" onaction={act} onleave={() => rich?.focus('here')} />
    {:else}
      <span class="hint" role="status">{unavailable ?? `Markdown${project ? ' · @ to mention' : ''} · [[ to link a page`}</span>
    {/if}
    <span class="mode">
      <IconButton
        icon="braces"
        size="sm"
        label={unavailable ? 'Try the rich editor again' : 'Edit as Markdown'}
        pressed={unavailable ? undefined : mode === 'source'}
        placement="bottom-end"
        onclick={() => (unavailable ? load() : switchMode())}
      />
    </span>
  </div>

  {#if plain}
    <div class="text" class:as-rich={mode === RICH && !unavailable}>
      <SourceArea bind:this={source} bind:value id="{uid}-text" rows={minRows} {project} {placeholder} {field} {onkey} />
    </div>
  {:else if phase !== 'ready'}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (it takes the typing until the editor is there) -->
    <div class="text pad" tabindex="0" role="textbox" aria-multiline="true" aria-busy="true" {...field} onkeydown={keepTyping} {@attach standIn}>
      <Markdown {project} source={value} still />
    </div>
  {/if}
  {#if mode === RICH}
    <div
      class="text rich"
      hidden={phase !== 'ready'}
      bind:this={holder}
      onfocusout={() => (flush(), setTimeout(() => !rich?.focused && suggest.close(), 150))}
      oncompositionend={() => setTimeout(lookForPicks, 30)}
      onscroll={() => suggest.current && placeList()}
    ></div>
    {#if phase === 'ready'}
      {#if format.empty}<p class="placeholder" aria-hidden="true">{placeholder}</p>{/if}
      <SuggestList {suggest} style={spot} />
      {#if linking}
        <LinkPanel
          href={format.href}
          style={spot}
          onset={(href) => ((linking = false), rich.setLink(href))}
          onclose={() => ((linking = false), rich?.focus('here'))}
        />
      {/if}
    {/if}
  {/if}

  {#if error}<p class="error" id="{uid}-err" role="alert">{error}</p>{/if}
  {#if !hideActions}
    <div class="actions">
      {#if writesPaused()}<PausedNote />{:else}<span class="keys"><Kbd keys="mod+enter" subtle /> to {saveLabel.toLowerCase()}</span>{/if}
      {#if oncancel}<Button size="sm" variant="ghost" onclick={cancel}>Cancel</Button>{/if}
      <Button size="sm" variant="primary" loading={saving} disabled={writesPaused()} onclick={save}>{saveLabel}</Button>
    </div>
  {/if}
</div>

<style>
  .editor {
    position: relative;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    background: var(--surface);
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
    min-height: 37px;
    padding: var(--space-1);
    border-bottom: 1px solid var(--border);
    border-radius: calc(var(--radius-md) - 1px) calc(var(--radius-md) - 1px) 0 0;
    background: var(--surface-2);
  }
  .mode {
    margin-left: auto;
  }
  .hint {
    padding-left: var(--space-2);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .rich,
  .pad {
    max-height: min(70vh, 640px);
    overflow-y: auto;
    outline: none;
  }
  .pad,
  .rich :global(.ProseMirror) {
    min-height: max(76px, calc(var(--rows) * 1.6 * var(--text-md) + 2 * var(--space-3)));
    padding: var(--space-3);
  }
  .rich :global(.ProseMirror) {
    /* The measure of the reading view, so lines break where they will. */
    max-width: calc(75ch + 2 * var(--space-3));
  }
  /* The plain field that stands in for an empty rich surface looks like it. */
  .as-rich :global(textarea) {
    min-height: max(76px, calc(var(--rows) * 1.6 * var(--text-md) + 2 * var(--space-3)));
    font-family: inherit;
    font-size: var(--text-md);
    resize: none;
  }
  .placeholder {
    position: absolute;
    top: 37px;
    left: 0;
    right: 0;
    margin: 0;
    padding: var(--space-3);
    overflow: hidden;
    color: var(--text-faint);
    font-size: var(--text-md);
    line-height: 1.6;
    text-overflow: ellipsis;
    white-space: nowrap;
    pointer-events: none;
  }
  .error {
    margin: 0;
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
