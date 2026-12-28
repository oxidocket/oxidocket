<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Markdown as text: the editor's source mode.
  import { onDestroy, tick, untrack } from 'svelte';
  import { fenceTracker } from '../lib/codeFences.js';
  import { succeed, typeChanges, typeInto } from '../lib/typeInto.js';
  import { filesAsText } from './fileText.js';
  import { keepEnds } from './keepSource.js';
  import SuggestList from './SuggestList.svelte';
  import { Suggest } from './suggest.svelte.js';
  import { markdownOf, putIn } from './suggestions.js';
  import { caretIn, underCaret } from './underCaret.js';

  /** `onkey` returns whether it used the key. `field`: attributes for the textarea. `outside`: text as it is copied.
   * @type {{ value: string, id: string, rows: number, project: string, placeholder: string, field: Record<string, any>, onkey: (e: KeyboardEvent) => boolean, outside?: (text: string) => string }} */
  let { value = $bindable(), id, rows, project, placeholder, field, onkey, outside = (text) => text } = $props();

  /** @type {HTMLTextAreaElement} */ let area = $state();
  let composing = false;
  let leaving;
  onDestroy(() => clearTimeout(leaving));

  // svelte-ignore state_referenced_locally (an id does not change)
  const suggest = new Suggest({
    id: `${id}-suggest`,
    project: () => project,
    onpick(picked, { start, length }) {
      const caret = start + length;
      const next = putIn(area.value, start, caret, markdownOf(picked));
      byUs(() => {
        const undoable = typeInto(area, next.value.slice(start, next.value.length - (area.value.length - caret)), start, caret);
        area.focus();
        area.setSelectionRange(next.caret, next.caret);
        return undoable;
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

  // Another text from outside was sent, thrown away or written by someone
  // else: undo must not bring back what was there.
  let fields = $state(0);
  /** @type {((area: HTMLTextAreaElement) => void) | null} */
  let takeOver = null;
  /** The one step back from what the browser could not type: it is lost with the field. @type {{ was: string, from: number, to: number, now: string } | null} */
  let step = null;
  /** Begin again with `value`, in a new field with the caret where it was. */
  export function begin() {
    if (!area) return;
    suggest.close();
    step = null;
    ended = value;
    takeOver = succeed(area, value.replace(/\r\n?/g, '\n'));
    fields++;
  }
  /** @param {HTMLTextAreaElement} node */
  function start(node) {
    if (takeOver) takeOver(node);
    else node.value = untrack(() => value);
    takeOver = null;
  }
  // What is typed comes back as it stands here already.
  $effect(() => {
    const next = value.replace(/\r\n?/g, '\n');
    untrack(() => area && next !== area.value && begin());
  });
  /** Whether the text changes by our hand: nothing is suggested for that. */
  let ours = false;
  /** @param {() => boolean} run changes the text; false if that cannot be undone */
  function byUs(run) {
    const { value: was, selectionStart: from, selectionEnd: to } = area;
    ours = true;
    const undoable = run();
    ours = false;
    if (undoable) return;
    begin();
    step = { was, from, to, now: area.value };
  }
  /** @param {KeyboardEvent} e */
  function stepBack(e) {
    if (!step || area.value !== step.now || e.key.toLowerCase() !== 'z' || !(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return false;
    e.preventDefault();
    area.value = step.was;
    area.setSelectionRange(step.from, step.to);
    write(area.value);
    begin();
    return true;
  }
  /** Change the text to `next`, which can be undone. */
  export const change = (next) => byUs(() => typeChanges(area, next.replace(/\r\n?/g, '\n')));

  // Grow with the text, up to a comfortable height.
  $effect(() => {
    value;
    if (!area) return;
    area.style.height = 'auto';
    area.style.height = `${Math.min(area.scrollHeight, 560)}px`;
  });

  /** @param {import('./suggest.svelte.js').How} how */
  function check(how) {
    if (!area) return;
    const { value: now, selectionStart: at, selectionEnd: end } = area;
    const before = now.slice(0, at);
    suggest.check(at === end && !isInFence(before) ? before : null, how, { at, after: now.slice(at, at + 2) });
    placeList();
  }
  let spot = $state('');
  function placeList() {
    if (suggest.current) spot = underCaret(caretIn(area), (area.offsetParent ?? document.body).getBoundingClientRect(), suggest.room);
  }
  function howTyped({ inputType = 'insertText' }) {
    if (ours || /^history|Paste|Drop|Yank/.test(inputType)) return 'change';
    return inputType.startsWith('delete') ? 'delete' : 'insert';
  }
  function isInFence(before) {
    if (!/`{3}|~{3}/.test(before)) return false;
    const track = fenceTracker();
    return ['open', 'code'].includes(before.split('\n').map(track).at(-1));
  }

  export const caretRect = () => (area ? caretIn(area) : null);
  /** The caret's offset in the text, or null while something is selected. */
  export const caret = () => (area && area.selectionStart === area.selectionEnd ? area.selectionStart : null);
  /** Wait until no word is being composed and nothing picked. */
  export async function settled() {
    while (area && (composing || suggest.open)) await new Promise((done) => setTimeout(done, 50));
  }
  /** Focus with the caret at the end. */
  export function focus() {
    // Not into the field that is about to go.
    if (takeOver) return void tick().then(focus);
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
    if (!area) return;
    area.focus();
    byUs(() => typeInto(area, text));
  }
</script>

<!-- The textarea is a combobox for what can be picked while writing (role, aria-expanded,
     aria-activedescendant into the listbox). axe's `aria-allowed-role`
     flags role=combobox on <textarea> (ARIA in HTML lists no roles for
     it); this is a deliberate, recorded exception: a multi-line combobox
     is the pattern that tells screen readers suggestions are available. -->
{#key fields}
<textarea
  bind:this={area}
  {id}
  {rows}
  {placeholder}
  spellcheck="true"
  {@attach start}
  oninput={(e) => (write(area.value), check(howTyped(e)))}
  onkeydown={(e) => suggest.key(e) || stepBack(e) || onkey(e)}
  onclick={() => check('caret')}
  {oncopy}
  oncut={oncopy}
  {onpaste}
  onkeyup={() => check('caret')}
  onscroll={placeList}
  onblur={() => (leaving = setTimeout(() => document.activeElement !== area && suggest.close(), 150))}
  oncompositionstart={() => (composing = true)}
  oncompositionend={() => (composing = false)}
  role="combobox"
  aria-expanded={suggest.open}
  {...suggest.aria}
  {...field}
></textarea>
{/key}
<SuggestList {suggest} style={spot} caret={() => caretIn(area)} />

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
