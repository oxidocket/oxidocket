<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Markdown as text: the editor's source mode.
  import { fenceTracker } from '../lib/codeFences.js';
  import { filesAsText } from './fileText.js';
  import { keepEnds } from './keepSource.js';
  import SuggestList from './SuggestList.svelte';
  import { Suggest } from './suggest.svelte.js';
  import { markdownOf, putIn } from './suggestions.js';

  /** `onkey` returns whether it used the key. `field`: attributes for the textarea. `outside`: text as it is copied.
   * @type {{ value: string, id: string, rows: number, project: string, placeholder: string, field: Record<string, any>, onkey: (e: KeyboardEvent) => boolean, outside?: (text: string) => string }} */
  let { value = $bindable(), id, rows, project, placeholder, field, onkey, outside = (text) => text } = $props();

  /** @type {HTMLTextAreaElement} */ let area = $state();
  let composing = false;

  // svelte-ignore state_referenced_locally (an id does not change)
  const suggest = new Suggest({
    id: `${id}-suggest`,
    project: () => project,
    onpick(picked, { start, length }) {
      const next = putIn(area.value, start, start + length, markdownOf(picked));
      write(next.value);
      queueMicrotask(() => {
        area?.focus();
        area?.setSelectionRange(next.caret, next.caret);
      });
    },
  });

  // A textarea turns every line end into `\n`. Give each line of a text that
  // came with others its own back.
  let ended = value;
  $effect(() => {
    if (/[\r\n]/.test(value)) ended = value;
  });
  function write(text) {
    value = keepEnds(ended, text);
  }

  // Grow with the text, up to a comfortable height.
  $effect(() => {
    value;
    if (!area) return;
    area.style.height = 'auto';
    area.style.height = `${Math.min(area.scrollHeight, 560)}px`;
  });

  function check() {
    if (composing || !area) return;
    const before = area.value.slice(0, area.selectionStart);
    suggest.check(area.selectionStart === area.selectionEnd && !isInFence(before) ? before : null);
  }
  function isInFence(before) {
    if (!/`{3}|~{3}/.test(before)) return false;
    const track = fenceTracker();
    return ['open', 'code'].includes(before.split('\n').map(track).at(-1));
  }

  /** The caret's offset in the text. */
  export const caret = () => area?.selectionStart ?? 0;
  /** Wait until no word is being composed and nothing picked. */
  export async function settled() {
    while (area && (composing || suggest.open)) await new Promise((done) => setTimeout(done, 50));
  }
  /** Focus with the caret at the end. */
  export function focus() {
    area?.focus();
    area?.setSelectionRange(area.value.length, area.value.length);
  }
  /** Name files at the caret, `{ id, name, isImage }`. */
  export function insertFiles(files) {
    const { value: now, selectionStart, selectionEnd } = area;
    insertText(filesAsText(files, now.slice(0, selectionStart), now.slice(selectionEnd)));
  }
  /** Select where a file is named. */
  export function showFile(id) {
    const at = area.value.toLowerCase().indexOf(id);
    if (at < 0) return;
    const from = area.value.lastIndexOf('\n', at) + 1;
    const end = area.value.indexOf('\n', at);
    area.focus();
    area.setSelectionRange(from, end < 0 ? area.value.length : end);
  }
  /** What was copied last, and what it became outside. */
  let copied = null;
  function oncopy(e) {
    const selected = area.value.slice(area.selectionStart, area.selectionEnd);
    const real = outside(selected);
    copied = real === selected ? null : { selected, real };
    if (!copied) return;
    e.preventDefault();
    e.clipboardData.setData('text/plain', real);
    if (e.type === 'cut') insertText('');
  }
  /** Back in the text it was copied from, a file is that file again. */
  function onpaste(e) {
    if (!copied || e.clipboardData.getData('text/plain').replace(/\r\n/g, '\n') !== copied.real) return;
    e.preventDefault();
    insertText(copied.selected);
  }
  /** Insert text at the caret as if typed: one undoable insertion. */
  export function insertText(text) {
    area?.focus();
    if (document.execCommand?.(text ? 'insertText' : 'delete', false, text)) return;
    const { value: now, selectionStart, selectionEnd } = area;
    write(now.slice(0, selectionStart) + text + now.slice(selectionEnd));
  }
</script>

<!-- The textarea is a combobox for what can be picked while writing (role, aria-expanded,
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
  {oncopy}
  oncut={oncopy}
  {onpaste}
  onkeyup={(e) => (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') && !suggest.open && check()}
  onblur={() => setTimeout(suggest.close, 150)}
  oncompositionstart={() => (composing = true)}
  oncompositionend={() => ((composing = false), check())}
  role="combobox"
  aria-expanded={suggest.open}
  {...suggest.aria}
  {...field}
></textarea>
<SuggestList {suggest} style="left: var(--space-2)" />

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
