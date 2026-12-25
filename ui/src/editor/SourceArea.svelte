<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Markdown as text: the editor's source mode.
  import { insertMention } from '../lib/mentions.js';
  import MentionList from './MentionList.svelte';
  import { MentionSuggest } from './mentionSuggest.svelte.js';

  /** `onkey` returns whether it used the key. `field`: attributes for the textarea.
   * @type {{ value: string, id: string, rows: number, project: string, placeholder: string, field: Record<string, any>, onkey: (e: KeyboardEvent) => boolean }} */
  let { value = $bindable(), id, rows, project, placeholder, field, onkey } = $props();

  /** @type {HTMLTextAreaElement} */ let area = $state();
  let composing = false;

  // svelte-ignore state_referenced_locally (an id does not change)
  const suggest = new MentionSuggest({
    id: `${id}-mentions`,
    project: () => project,
    onpick(user, at) {
      const next = insertMention(area.value, at, user.username);
      write(next.value);
      queueMicrotask(() => {
        area?.focus();
        area?.setSelectionRange(next.caret, next.caret);
      });
    },
  });

  // A textarea turns every line end into `\n`. Give a text that came with
  // `\r\n` its own back, so an edit does not touch every line.
  const crlf = (text) => /\r\n/.test(text) && !/(?<!\r)\n/.test(text);
  let windows = crlf(value);
  $effect(() => {
    if (value.includes('\n')) windows = crlf(value);
  });
  function write(text) {
    value = windows ? text.replace(/\r?\n/g, '\r\n') : text;
  }

  // Grow with the text, up to a comfortable height.
  $effect(() => {
    value;
    if (!area) return;
    area.style.height = 'auto';
    area.style.height = `${Math.min(area.scrollHeight + 2, 560)}px`;
  });

  function check() {
    if (composing || !area) return;
    suggest.check(area.selectionStart === area.selectionEnd ? area.value.slice(0, area.selectionStart) : null);
  }

  /** The caret's offset in the text. */
  export const caret = () => area?.selectionStart ?? 0;
  /** Wait until no word is being composed and no person picked. */
  export async function settled() {
    while (area && (composing || suggest.open)) await new Promise((done) => setTimeout(done, 50));
  }
  /** Focus with the caret at the end. */
  export function focus() {
    area?.focus();
    area?.setSelectionRange(area.value.length, area.value.length);
  }
  /** Insert text at the caret as if typed: one undoable insertion. */
  export function insertText(text) {
    area?.focus();
    if (!document.execCommand?.('insertText', false, text)) write(area.value + text);
  }
</script>

<!-- With `project`, the textarea is an @mention combobox (role, aria-expanded,
     aria-activedescendant into the listbox). axe's `aria-allowed-role`
     flags role=combobox on <textarea> (ARIA in HTML lists no roles for
     it); this is a deliberate, recorded exception: a multi-line combobox
     is the pattern that tells screen readers suggestions are available. -->
<textarea
  bind:this={area}
  {id}
  {rows}
  {placeholder}
  {value}
  spellcheck="true"
  oninput={() => (write(area.value), check())}
  onkeydown={(e) => suggest.key(e) || onkey(e)}
  onclick={check}
  onkeyup={(e) => (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') && !suggest.open && check()}
  onblur={() => setTimeout(suggest.close, 150)}
  oncompositionstart={() => (composing = true)}
  oncompositionend={() => ((composing = false), check())}
  role={project ? 'combobox' : undefined}
  aria-expanded={project ? suggest.open : undefined}
  {...suggest.aria}
  {...field}
></textarea>
<MentionList {suggest} style="left: var(--space-2)" />

<style>
  textarea {
    display: block;
    width: 100%;
    min-height: 96px;
    padding: var(--space-3);
    border: 0;
    resize: vertical;
    background: transparent;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    line-height: 1.6;
  }
  textarea:focus-visible {
    outline: none;
  }
</style>
