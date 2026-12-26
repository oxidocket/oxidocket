<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The OQL editor: a textarea over a coloured copy of its text, so the
  // caret, selection, undo and IME stay native. Suggestions come from
  // /search/suggest at the caret, problems from /search/validate, both in the
  // server's character offsets (lib/oql/offsets.js).
  //
  // Drop-in for a <Textarea> (same label / hint / error / bind:value):
  //
  //   <OqlEditor label="Query" bind:value={form.oql} error={err('filter_oql')} oqlError={e?.problem?.oql_error} />
  //
  // `error` is any message about the field (e.g. the server refusing hard WIP
  // limits for this query); `oqlError` underlines a server-located problem
  // until the text changes. `onrun` makes Enter and Ctrl/⌘-Enter run it.
  import { tick, untrack } from 'svelte';
  import Field from '../components/Field.svelte';
  import Icon from '../components/Icon.svelte';
  import Kbd from '../components/Kbd.svelte';
  import { api } from '../lib/api.js';
  import { tokenize } from '../lib/oql/tokens.js';
  import { paint } from '../lib/oql/paint.js';
  import { spanOf, toScalar } from '../lib/oql/offsets.js';
  import { applyFix, applySuggestion, didYouMean } from '../lib/oql/edit.js';
  import Prose from './Prose.svelte';

  const VALIDATE_MS = 220;
  const SUGGEST_MS = 90;
  const KIND_LABEL = { field: 'Field', operator: 'Operator', keyword: 'Keyword', function: 'Function', value: 'Value' };

  /**
   * @type {{ value?: string, label?: string, hint?: string, error?: string|string[], oqlError?: any,
   *          onrun?: (oql: string) => void, placeholder?: string, hideLabel?: boolean, optional?: boolean,
   *          id?: string, autofocus?: boolean, validate?: boolean, class?: string,
   *          status?: import('svelte').Snippet, actions?: import('svelte').Snippet }}
   */
  let {
    value = $bindable(''),
    label = 'Query',
    hint,
    error,
    oqlError = null,
    onrun,
    placeholder = 'status = "In Progress" AND assignee = me()',
    hideLabel = false,
    optional,
    id,
    autofocus = false,
    validate = true,
    class: cls = '',
    status: statusExtra,
    actions,
  } = $props();

  const uid = $props.id();
  /** @type {HTMLTextAreaElement} */ let input = $state();
  /** @type {HTMLElement} */ let box = $state();
  /** @type {HTMLElement} */ let listEl = $state();

  let focused = $state(false);
  let cursor = $state(0);
  /** The last validation, for the text it checked. */
  let check = $state.raw(null);
  let checking = $state(false);
  /** Suggestions for `{ text, cursor }`; only valid while both still hold. */
  let sugg = $state.raw(null);
  let open = $state(false);
  let active = $state(0);
  let chosen = $state(false);
  let popPos = $state({ left: 0, top: 0 });
  /** The server-located problem passed in, until the text changes. */
  let pinned = $state.raw(null);

  $effect(() => {
    const e = oqlError;
    untrack(() => (pinned = e ? { text: value, error: e } : null));
  });

  const live = $derived(check && check.text === value ? check : null);
  const problem = $derived(live?.error ?? (pinned?.text === value ? pinned.error : null));
  const warnings = $derived(live?.warnings ?? []);
  const fix = $derived(problem ? didYouMean(problem) : null);
  const fieldErrors = $derived((Array.isArray(error) ? error : error ? [error] : []).filter(Boolean));
  // A problem at the very end while you type is the query being unfinished,
  // not a mistake: say so quietly.
  const unfinished = $derived(!!problem && focused && cursor === value.length && problem.position + problem.length >= toScalar(value, value.length) && !fix);
  // What is already typed in full is not worth suggesting.
  const items = $derived(sugg && sugg.text === value && sugg.cursor === cursor ? sugg.result.suggestions.filter((s) => s.insert !== sugg.result.prefix) : []);
  const showList = $derived(open && focused && items.length > 0);

  const ranges = $derived.by(() => {
    const out = [];
    if (problem) {
      const [start, end] = spanOf(value, problem);
      out.push({ start, end, mark: 'error' });
    }
    for (const w of warnings) {
      const [start, end] = spanOf(value, w);
      if (end > start) out.push({ start, end, mark: 'warn' });
    }
    out.push({ start: cursor, end: cursor, mark: 'caret' });
    return out;
  });
  const segments = $derived(paint(tokenize(value), ranges));

  // ---- validation (debounced, newest wins)
  $effect(() => {
    if (!validate) return;
    const text = value;
    if (!text.trim()) {
      untrack(() => {
        check = { text, valid: true, error: null, warnings: [] };
        checking = false;
      });
      return;
    }
    const ctrl = new AbortController();
    untrack(() => (checking = true));
    const timer = setTimeout(async () => {
      try {
        const res = await api.get(`/search/validate?oql=${encodeURIComponent(text)}`, { signal: ctrl.signal });
        if (!ctrl.signal.aborted) check = { text, valid: res.valid, error: res.error, warnings: res.warnings ?? [] };
      } catch {
        /* offline or rate limited: keep the last result */
      } finally {
        if (!ctrl.signal.aborted) checking = false;
      }
    }, VALIDATE_MS);
    return () => (clearTimeout(timer), ctrl.abort());
  });

  // ---- suggestions at the caret
  let suggestTimer = 0;
  let suggestCtrl = null;
  function requestSuggestions({ now = false } = {}) {
    clearTimeout(suggestTimer);
    suggestCtrl?.abort();
    const text = value;
    const at = cursor;
    const ctrl = (suggestCtrl = new AbortController());
    suggestTimer = setTimeout(
      async () => {
        try {
          const result = await api.get(`/search/suggest?oql=${encodeURIComponent(text)}&cursor_pos=${toScalar(text, at)}`, { signal: ctrl.signal });
          if (ctrl.signal.aborted) return;
          sugg = { text, cursor: at, result };
          active = 0;
          chosen = false;
        } catch {
          /* a 429 or a network blip: the next keystroke asks again */
        }
      },
      now ? 0 : SUGGEST_MS,
    );
  }
  $effect(() => () => (clearTimeout(suggestTimer), suggestCtrl?.abort()));

  function syncCursor() {
    if (!input) return;
    const at = input.selectionStart === input.selectionEnd ? input.selectionStart : -1;
    if (at < 0) return (open = false);
    if (at !== cursor) {
      cursor = at;
      if (open) requestSuggestions();
    }
  }

  function onInput() {
    cursor = input.selectionStart;
    open = true;
    requestSuggestions();
  }

  // Keep the list next to the caret.
  $effect(() => {
    if (!showList) return;
    segments;
    tick().then(() => {
      const caret = box?.querySelector('.caret');
      if (!caret || !box) return;
      const width = Math.min(380, box.clientWidth);
      popPos = { left: Math.max(0, Math.min(caret.offsetLeft - 12, box.clientWidth - width)), top: caret.offsetTop + caret.offsetHeight + 6, width };
    });
  });
  $effect(() => {
    if (!showList || !listEl) return;
    // Scroll the list only: scrollIntoView would also scroll the page.
    const el = listEl.querySelector(`#${CSS.escape(`${uid}-s-${active}`)}`);
    if (!el) return;
    const top = el.offsetTop - listEl.offsetTop;
    const bottom = top + el.offsetHeight;
    if (top < listEl.scrollTop) listEl.scrollTop = top;
    else if (bottom > listEl.scrollTop + listEl.clientHeight) listEl.scrollTop = bottom - listEl.clientHeight;
  });

  /**
   * Apply an edit as if typed, so Ctrl/⌘-Z undoes it (and the typing before
   * it stays undoable). Assigning the value would wipe the undo history, so
   * that is only the fallback where `insertText` is unavailable.
   * @param {import('../lib/oql/edit.js').Edit} edit
   */
  async function applyEdit(edit) {
    let applied = false;
    if (input) {
      input.focus();
      input.setSelectionRange(edit.start, edit.end);
      try {
        applied = document.execCommand('insertText', false, edit.insert) && input.value === edit.text;
      } catch {
        applied = false;
      }
    }
    if (!applied) value = edit.text;
    cursor = edit.cursor;
    await tick();
    input?.focus();
    input?.setSelectionRange(edit.cursor, edit.cursor);
  }

  async function accept(item) {
    if (!sugg || !item) return;
    const next = applySuggestion(sugg.text, sugg.result, item);
    await applyEdit(next);
    open = true;
    requestSuggestions({ now: true });
  }

  async function applyCorrection() {
    const next = problem && applyFix(value, problem);
    if (next) await applyEdit(next);
  }

  function onKey(e) {
    // Keys that finish an IME composition belong to the IME.
    if (e.isComposing || e.keyCode === 229) return;
    const mod = e.metaKey || e.ctrlKey;
    if (showList) {
      const n = items.length;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        active = (active + (e.key === 'ArrowDown' ? 1 : -1) + n) % n;
        chosen = true;
        return e.preventDefault();
      }
      if ((e.key === 'Tab' && !e.shiftKey) || (e.key === 'Enter' && chosen && !mod)) {
        e.preventDefault();
        return accept(items[active]);
      }
      if (e.key === 'Escape') {
        open = false;
        e.preventDefault();
        return e.stopPropagation();
      }
    }
    if (e.key === ' ' && e.ctrlKey) {
      e.preventDefault();
      open = true;
      return requestSuggestions({ now: true });
    }
    if (e.key === 'Enter' && onrun && !e.shiftKey) {
      e.preventDefault();
      open = false;
      onrun(value);
    }
  }

  export function focus() {
    input?.focus();
  }

  $effect(() => {
    if (autofocus) untrack(() => tick().then(() => input?.focus({ preventScroll: true })));
  });

  const kindOf = (k) => k ?? 'value';
</script>

<!-- Field errors are shown below with the query problems, as full sentences with code. -->
<Field {label} {hint} {optional} {hideLabel} {id} class="oql-field {cls}">
  {#snippet children(f)}
    <div class="oql" class:focused class:invalid={fieldErrors.length > 0 || (!!problem && !unfinished)} bind:this={box}>
      <div class="stack">
        <div class="paint" class:unfinished aria-hidden="true">{#if value}{#each segments as s, i (i)}<span class="t-{s.type} {s.marks.join(' ')}">{s.text}</span>{/each}{'\n'}{:else}<span class="example">{placeholder}</span>{/if}</div>
        <textarea
          bind:this={input}
          bind:value
          id={f.id}
          rows="1"
          spellcheck="false"
          autocomplete="off"
          autocapitalize="off"
          {placeholder}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={showList}
          aria-controls="{uid}-list"
          aria-activedescendant={showList ? `${uid}-s-${active}` : undefined}
          aria-describedby={[f.describedby, `${uid}-status`].filter(Boolean).join(' ')}
          aria-invalid={fieldErrors.length > 0 || !!problem || undefined}
          oninput={onInput}
          onkeydown={onKey}
          onkeyup={syncCursor}
          onclick={() => (syncCursor(), (open = true), requestSuggestions())}
          onselect={syncCursor}
          onfocus={() => (focused = true)}
          onblur={() => ((focused = false), (open = false))}
        ></textarea>
      </div>
      {#if actions}<div class="actions">{@render actions()}</div>{/if}

      {#if showList}
        <div class="suggest" style:left="{popPos.left}px" style:top="{popPos.top}px" style:width="{popPos.width}px">
          <ul id="{uid}-list" role="listbox" aria-label="Suggestions" bind:this={listEl}>
            {#each items as s, i (i)}
              <li
                id="{uid}-s-{i}"
                role="option"
                aria-selected={i === active}
                class="opt"
                onpointerdown={(e) => (e.preventDefault(), accept(s))}
                onpointermove={() => (active = i)}
              >
                <span class="kind k-{kindOf(s.kind)}" title={KIND_LABEL[s.kind] ?? ''}></span>
                <span class="label mono">{s.label}</span>
                {#if s.detail}<span class="detail">{s.detail}</span>{/if}
              </li>
            {/each}
          </ul>
          <div class="keys"><span><Kbd keys="tab" subtle /> insert</span><span><Kbd keys="arrowup" subtle /><Kbd keys="arrowdown" subtle /> choose</span>{#if onrun}<span><Kbd keys="mod+enter" subtle /> run</span>{/if}</div>
        </div>
      {/if}
    </div>

    <div class="status" id="{uid}-status" aria-live="polite">
      {#each fieldErrors as message, i (i)}
        <p class="problem"><Icon name="alert" size={14} /><span class="msg"><Prose text={message} capital /></span></p>
      {/each}
      {#if problem}
        <p class="problem" class:unfinished>
          <Icon name={unfinished ? 'pencil' : 'alert'} size={14} />
          <span><span class="msg"><Prose text={problem.message} capital /></span>{#if problem.hint && !fix}<span class="hint"><Prose text={problem.hint} /></span>{/if}</span>
          {#if fix}
            <button type="button" class="fix" onclick={applyCorrection} onpointerdown={(e) => e.preventDefault()}>Use <code>{fix}</code></button>
          {/if}
        </p>
      {/if}
      {#each warnings as w, i (i)}
        <p class="warning"><Icon name="info" size={14} /><span><Prose text={w.message} capital />{#if w.hint}<span class="hint"><Prose text={w.hint} /></span>{/if}</span></p>
      {/each}
      {#if !problem && !fieldErrors.length && !warnings.length && validate && value.trim()}
        <p class="ok" class:pending={checking}>{#if checking}Checking…{:else}<Icon name="check" size={14} />Valid query{/if}</p>
      {/if}
      {#if statusExtra}{@render statusExtra()}{/if}
    </div>
  {/snippet}
</Field>

<style>
  .oql {
    position: relative;
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    background: var(--surface-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    transition:
      border-color var(--dur-1) var(--ease-out),
      box-shadow var(--dur-2) var(--ease-out),
      background-color var(--dur-1) var(--ease-out);
  }
  .oql:hover {
    border-color: var(--text-muted);
  }
  .oql.focused {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 28%, transparent);
    background: var(--surface);
  }
  .oql.invalid {
    border-color: var(--danger);
  }
  .oql.invalid.focused {
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--danger) 24%, transparent);
  }
  .stack {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }
  .paint,
  textarea {
    grid-area: 1 / 1;
    margin: 0;
    padding: 9px var(--space-3);
    font-family: var(--font-mono);
    font-size: 0.9375rem;
    line-height: 1.6;
    letter-spacing: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    tab-size: 2;
    border: 0;
  }
  .paint {
    color: var(--text);
    pointer-events: none;
    min-height: calc(1.6em + 18px);
  }
  textarea {
    resize: none;
    overflow: hidden;
    background: transparent;
    color: transparent;
    caret-color: var(--text);
    outline: none;
  }
  /* One line, like the field. (Chromium cuts a placeholder without a sign while the field has the focus.) */
  .example {
    display: block;
    overflow: hidden;
    color: var(--text-faint);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  textarea::placeholder {
    color: transparent;
    white-space: nowrap;
  }
  textarea::selection {
    background: var(--selection);
    color: transparent;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: 5px 5px 0 0;
  }

  /* Syntax: the same colours mark suggestion kinds below. */
  .t-field {
    color: var(--accent);
  }
  .t-op {
    color: var(--copper);
  }
  .t-string,
  .t-number,
  .t-open {
    color: var(--info);
  }
  .t-function {
    color: var(--warn);
  }
  .t-keyword {
    color: var(--text-muted);
    font-weight: var(--weight-semibold);
  }
  .t-paren,
  .t-comma {
    color: var(--text-faint);
  }
  .error {
    text-decoration: underline wavy var(--danger);
    text-decoration-skip-ink: none;
    text-underline-offset: 4px;
    text-decoration-thickness: 1.5px;
  }
  .warn {
    text-decoration: underline dotted var(--warn);
    text-underline-offset: 4px;
    text-decoration-thickness: 2px;
  }
  .t-gap.error::after {
    content: '';
    display: inline-block;
    width: 0.9em;
    height: 0.5em;
    margin-left: 2px;
    border-bottom: 2px solid var(--danger);
    vertical-align: baseline;
  }
  .caret {
    display: inline-block;
    width: 0;
    height: 1.2em;
    vertical-align: text-bottom;
  }

  .suggest {
    position: absolute;
    z-index: var(--z-popover);
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3);
    overflow: hidden;
  }
  ul {
    max-height: 264px;
    overflow-y: auto;
    padding: var(--space-1);
    margin: 0;
    list-style: none;
    overscroll-behavior: contain;
  }
  .opt {
    display: grid;
    grid-template-columns: 8px auto 1fr;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 32px;
    padding: 0 var(--space-2-5);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .opt[aria-selected='true'] {
    background: var(--surface-3);
  }
  .kind {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    background: var(--text-faint);
  }
  .k-field {
    background: var(--accent);
  }
  .k-operator {
    background: var(--copper);
  }
  .k-value {
    background: var(--info);
  }
  .k-function {
    background: var(--warn);
  }
  .k-keyword {
    background: var(--text-muted);
  }
  .label {
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .detail {
    min-width: 0;
    font-size: var(--text-xs);
    color: var(--text-muted);
    text-align: right;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .keys {
    display: flex;
    gap: var(--space-3);
    padding: var(--space-1-5) var(--space-3);
    border-top: 1px solid var(--border);
    background: var(--surface-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .keys span {
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }

  .status {
    display: grid;
    gap: var(--space-1);
    margin-top: var(--space-1-5);
    font-size: var(--text-sm);
  }
  .status:empty {
    display: none;
  }
  .status p {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1-5);
    margin: 0;
  }
  .status p > :global(svg) {
    flex: none;
    margin-top: 3px;
  }
  .problem {
    color: var(--danger);
  }
  .problem .msg {
    color: var(--text);
  }
  .problem.unfinished {
    color: var(--text-faint);
  }
  .problem.unfinished .msg {
    color: var(--text-muted);
  }
  .unfinished .error {
    text-decoration-color: var(--text-faint);
  }
  .unfinished .t-gap.error::after {
    border-bottom-color: var(--text-faint);
  }
  .hint {
    color: var(--text-muted);
    margin-left: var(--space-1-5);
  }
  .fix {
    flex: none;
    margin-left: var(--space-1);
    padding: 0 var(--space-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .fix:hover {
    border-color: var(--accent);
  }
  .fix code {
    font-family: var(--font-mono);
    color: var(--accent);
  }
  .warning {
    color: var(--warn);
  }
  .warning > span {
    color: var(--text);
  }
  .ok {
    color: var(--accent);
    font-size: var(--text-xs);
  }
  .ok.pending {
    color: var(--text-faint);
  }
  @media (max-width: 560px) {
    .keys {
      display: none;
    }
  }
</style>
