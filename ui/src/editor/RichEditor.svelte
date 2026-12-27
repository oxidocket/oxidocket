<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Markdown, edited as it will read or as source. `value` is always Markdown,
  // and text nobody touched stays as it was. ⌘/Ctrl+Enter saves, Esc cancels.
  //
  // The rich engine is large, so it is loaded when it is needed. Until then an
  // empty editor is a plain text field you can type in, and one with text
  // shows the reading view and keeps what you type.
  //
  // `text` is what is edited. It names files that are still on their way by an
  // id of this tab (uploads/uploads.svelte.js); `value` never does.
  import { onDestroy, tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import Markdown from '../issues/Markdown.svelte';
  import { isHeavy } from '../lib/denseText.js';
  import { fileIds, replaceIds, withoutFiles } from '../lib/attachments.js';
  import { holdPlace } from '../lib/keepPlace.js';
  import { reveal } from '../lib/reveal.js';
  import { mentionNames } from '../lib/mentions.js';
  import { typedText } from '../lib/typeahead.js';
  import { difference, movedBy } from '../lib/typeInto.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { mentionResolver, requestMentions } from '../state/mentions.svelte.js';
  import { guardUnsaved, watchFiles, watchUnsaved } from '../state/leaveGuard.js';
  import { session } from '../state/session.svelte.js';
  import { errorText } from '../state/issues.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { holdsFiles, pastedFiles, takePictures } from '../uploads/fromClipboard.js';
  import { askAbout, bringHere, strangersIn } from '../uploads/strangers.svelte.js';
  import HeldSave from '../uploads/HeldSave.svelte';
  import UploadList from '../uploads/UploadList.svelte';
  import { cleanText, follow, take, takeKnown, uploadOf, uploadedAs, uploadsIn, watchUploads, withRealIds } from '../uploads/uploads.svelte.js';
  import BlockBar from './BlockBar.svelte';
  import FieldPanel from './FieldPanel.svelte';
  import LinkPanel from './LinkPanel.svelte';
  import { rememberMode, rememberedMode } from './mode.js';
  import SourceArea from './SourceArea.svelte';
  import { Suggest } from './suggest.svelte.js';
  import { underCaret } from './underCaret.js';
  import SuggestList from './SuggestList.svelte';
  import Toolbar from './Toolbar.svelte';

  const uid = $props.id();

  /** @type {{ value?: string, label: string, placeholder?: string, saveLabel?: string, saving?: boolean,
   *           autofocus?: boolean, minRows?: number, onsave?: (text: string) => void, oncancel?: () => void,
   *           hideActions?: boolean, error?: string, project?: string, ondraft?: (text: string) => void }}
   * `project` (key or id) turns on files, and @mention suggestions for people who can see it.
   * `hideActions`: whoever saves asks `ready()` first, and shows `held()` by the button.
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
  /** The reading view that stands in for the rich surface. @type {HTMLElement} */ let standIn = $state();
  let toolbar = $state();
  let width = $state(800);

  const NOTHING_ON = { on: {}, style: 'text', href: '', inTable: false, order: () => null, columns: 0, block: null, empty: true };
  let format = $state.raw(NOTHING_ON);
  let linking = $state(false);
  /** Where a popover for the caret stands. */
  let spot = $state('');

  // What to do once the rich surface is there.
  /** Letters, and texts that were pasted. @type {Array<string | { pasted: string }>} */ let ahead = [];
  /** Where in the reading view someone clicked, from its corner. @type {{ x: number, y: number } | null} */ let clicked = null;
  /** Where in it files were dropped. @type {{ x: number, y: number } | null} */ let droppedAt = null;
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
  let text = $state(untrack(() => value));
  /** `project`, also on the way out: then the issue it is read from can be gone. */
  let home = untrack(() => project);
  $effect.pre(() => void (home = project));
  /** What `value` was when we last wrote or took it. */
  let sent = untrack(() => value);
  let timer = null;
  let cost = 0;
  function changed() {
    clearTimeout(timer);
    timer = setTimeout(flush, Math.max(150, 4 * cost));
  }
  /** Bring `value` up to date with the rich surface. */
  export function flush() {
    if (waiting && !composing) return release();
    // Typed while the rich surface is still loading.
    if (ahead.length && !rich) {
      const typed = aheadText();
      ahead = [];
      write(text.replace(/\n+$/, '') + typed);
    }
    rich?.settle();
    if (timer === null || !rich) return;
    clearTimeout(timer);
    timer = null;
    const start = performance.now();
    const written = rich.getMarkdown();
    cost = performance.now() - start;
    write(written);
  }
  function write(written) {
    text = written;
    publish();
  }
  /** The ids of files that a move of the page changed, by those the text has. Undo can bring one back at any time. */
  let moved = $state.raw(/** @type {Map<string, string>} */ (new Map()));
  const clean = (text, project) => replaceIds(cleanText(text, project), moved);
  /** The page moved, and its files have other ids now. What is being written, the caret and the undo steps stay. @param {Map<string, string>} ids */
  export function moveFiles(ids) {
    flush();
    const next = new Map([...ids, ...uploadedAs(ids)]);
    for (const [id, now] of moved) next.set(id, ids.get(now) ?? now);
    for (const id of ids.values()) known.add(id);
    moved = next;
    publish();
  }
  function publish() {
    if (waiting) return;
    const now = clean(text, home);
    if (now === sent) return;
    value = sent = now;
    ondraft?.(now);
  }
  // A file has arrived, or will not.
  $effect(() => {
    void clean(text, project);
    untrack(() => value === sent && publish());
  });
  // Another text from outside: a draft, or an empty field after posting.
  $effect(() => {
    if (value !== sent) untrack(takeOver);
  });
  /** A word is being composed. Its end would not find the text that it began in. */
  let composing = false;
  /** Another text came meanwhile, and waits for the end of the word: what was here then. @type {{ was: string } | null} */
  let waiting = null;
  /** Take the text that waited, with what was composed since. */
  function release() {
    const { was } = waiting;
    rich?.settle();
    const written = rich ? rich.getMarkdown() : text;
    waiting = null;
    const mine = difference(was, written);
    const theirs = difference(was, value);
    value = value.slice(0, movedBy(theirs, mine.start)) + written.slice(mine.start, mine.until) + value.slice(movedBy(theirs, mine.end));
    begin();
    ondraft?.(value);
  }
  function composed() {
    composing = false;
    // The browser tells ProseMirror a little later.
    if (waiting) setTimeout(flush, 60);
  }
  const caretTop = () => (rich ?? source)?.caretRect()?.top;

  /** For the plain field that goes: returns what puts the caret back to its height on the screen, or else in view. */
  function holdCaret() {
    const top = caretTop();
    const holdPage = holdPlace(editor, caretTop);
    return () => {
      holder.scrollTop += caretTop() - top;
      reveal(holder.firstElementChild, rich.caretRect());
      // What the text cannot scroll itself.
      holdPage();
    };
  }

  function takeOver() {
    if (composing) return void (waiting ??= { was: rich ? rich.getMarkdown() : text });
    // Where you write stays where it is on the screen.
    if (within && editor) tick().then(holdPlace(editor, caretTop));
    text = sent = value;
    for (const id of fileIds(value)) known.add(id);
    clearTimeout(timer);
    timer = null;
    if (!rich) return;
    if (!isHeavy(text)) return rich.setMarkdown(text);
    unload();
    phase = 'heavy';
  }

  // ---- the rich surface ----------------------------------------------------
  const RICH = 'rich';
  $effect(() => {
    // Once it is source, it stays so while someone types, until they ask.
    if (mode === RICH && holder && (text || autofocus) && !untrack(() => unavailable)) load();
  });

  async function load() {
    const root = untrack(() => holder);
    if (!root || untrack(() => phase === 'loading' || phase === 'ready')) return;
    if (isHeavy(text)) {
      tried = phase === 'heavy';
      return standBack('heavy');
    }
    tried = false;
    phase = 'loading';
    try {
      const { mountRich } = await import('./rich.js');
      if (mode !== RICH || holder !== root) return;
      const started = text;
      const surface = await mountRich({
        root,
        value: started,
        files,
        attributes,
        remoteImages: () => session.prefs.remote_images === true,
        lookup: mentionResolver(project),
        onkey,
        onchange: changed,
        onselect: selected,
      });
      if (mode !== RICH || holder !== root) return void surface.destroy();
      const isWanted = () => mode === RICH && holder === root;
      const kept = await untilKept(surface, isWanted);
      if (!isWanted()) return void surface.destroy();
      if (isHeavy(text)) {
        surface.destroy();
        return standBack('heavy');
      }
      const focused = isInText();
      const caret = source ? { text, at: source.caret() ?? text.length } : (clicked ?? 'end');
      const scrolled = standIn?.scrollTop ?? 0;
      const hold = source && holdCaret();
      rich = surface;
      if (hold && !kept) surface.goOnAfter(text);
      else if (hold || text !== started) surface.setMarkdown(text);
      phase = 'ready';
      queueMicrotask(() => arrive(focused, caret, scrolled, hold));
    } catch (e) {
      console.warn('The rich editor could not be loaded', e);
      if (holder !== root) return;
      standBack('failed');
    }
  }

  /** Whether you are writing, and not in the bar, a menu or somewhere else. */
  const isInText = () => editor.contains(document.activeElement) && !!document.activeElement.closest('.text');
  // The rich surface comes to where the reading view was.
  function fromCorner(e) {
    const { left, top } = standIn.getBoundingClientRect();
    return { x: e.clientX - left, y: e.clientY - top };
  }
  function inWindow({ x, y }) {
    const { left, top } = holder.getBoundingClientRect();
    return { left: left + x, top: top + y };
  }
  /** So long nobody has typed when the rich surface takes the place of the plain field (ms). */
  const PAUSE = 400;
  /**
   * Wait while the change from the plain field to `surface` would be felt: between two keys, in a word
   * that is composed, or where the next letter would not come to stand as in the field (`keeps`).
   * True once it would not; false if there is something else to do first.
   */
  async function untilKept(surface, isWanted) {
    await source?.settled();
    let seen = null;
    let since = 0;
    let isTried = false;
    while (isWanted() && source && text && !pendingAction && !isHeavy(text)) {
      const caret = source.caret();
      const now = `${caret} ${text}`;
      if (now !== seen) {
        seen = now;
        since = performance.now();
        isTried = false;
      } else if (!isTried && caret !== null && performance.now() - since >= PAUSE) {
        if (surface.keeps(text, caret)) return true;
        isTried = true;
      }
      await new Promise((done) => setTimeout(done, 50));
      await source?.settled();
    }
    return false;
  }

  /** Edit the text as source instead. */
  function standBack(why) {
    const focused = isInText();
    if (!focused) flush();
    phase = why;
    const typed = aheadText();
    ahead = [];
    pendingAction = '';
    queueMicrotask(() => {
      if (focused) source?.focus();
      if (typed) source?.insertText(typed);
      putHeld(undefined, focused);
    });
  }

  /** `hold`: puts the caret back to where it was in the plain field, if that was there. */
  function arrive(focused, place, scrolled, hold) {
    if (!rich) return;
    holder.scrollTop = scrolled;
    // Whoever left meanwhile stays there, and finds the caret after what they typed.
    if (focused || hold || ahead.length) rich.place('x' in Object(place) ? { point: inWindow(place) } : place);
    if (focused) {
      rich.focus('here');
      hold?.();
    }
    for (const next of ahead) next.pasted ? rich.paste(next.pasted) : rich.type(next);
    const action = pendingAction;
    ahead = [];
    pendingAction = '';
    clicked = null;
    if (action && focused) act(action);
    putHeld(undefined, focused);
  }

  function unload() {
    composing = false;
    flush();
    ahead = [];
    pendingAction = '';
    clicked = null;
    clearTimeout(timer);
    timer = null;
    suggest.close();
    rich?.destroy();
    rich = null;
    linking = false;
    asking = '';
    format = NOTHING_ON;
    phase = 'idle';
  }
  onDestroy(() => {
    unload();
    settleSave(false);
    // Nobody sees them any more; the draft does not name them.
    uploadsIn(fileIds(text), home).filter((u) => u.isUnderWay).forEach((u) => u.stop());
  });

  // ---- files --------------------------------------------------------------
  const ids = $derived(project ? fileIds(text) : []);
  const uploads = $derived(uploadsIn(ids, project));
  /** Not there yet, or failed, or waiting for an answer. */
  const coming = $derived(uploads.filter((u) => u.state !== 'done'));
  /** The names of the files that are not uploaded: a draft cannot keep them. */
  export const missing = () => [...toPut, ...coming].map((u) => u.name);
  // What was saved with the text is known to be fine; the rest may come from anywhere.
  const known = new Set(untrack(() => ids));
  const there = $derived(ids.filter((id) => !moved.has(id)));
  const strangers = $derived(strangersIn(there, project));
  // In another project they are not: some may have stayed behind.
  let knownIn = untrack(() => project);
  $effect(() => {
    if (knownIn !== project) known.clear();
    knownIn = project;
    follow(there, project);
    askAbout(there.filter((id) => !known.has(id)), project);
  });
  // The draft is kept without them, so leaving would lose them.
  const isLosing = $derived(coming.length > 0 || isAdding);
  /** A link to a place on this very screen takes nobody away. */
  const isHere = (href) => !!href && new URL(href, location.href).href.split('#')[0] === location.href.split('#')[0];
  $effect(() => {
    if (!isLosing) return;
    const forget = watchFiles(missing);
    const stop = hideActions ? watchUnsaved(() => isLosing) : guardUnsaved('', (href) => isLosing && !isHere(href));
    return () => (forget(), stop());
  });
  /** What rich.js and its views need to know of files. */
  const files = {
    get: (id) => uploadOf(id, project),
    watch: watchUploads,
    onalt: () => ask('alt'),
    now: (address) => replaceIds(address, moved),
    outside: (copied) => replaceIds(withRealIds(copied, project), moved),
    missing: (id) => coming.find((u) => u.id === id)?.name ?? '',
    ofData(html) {
      if (!project) return html;
      const took = takePictures(html, (file, kind) => takeKnown(file, kind, project).id);
      if (took.lost) toast.error(`${took.lost === 1 ? 'A picture' : `${took.lost} pictures`} could not be pasted. Copy ${took.lost === 1 ? 'it' : 'them'} one by one, or add the file.`);
      return took.html;
    },
  };

  /** Markdown as it is copied: without files that are not uploaded. Alone, they leave their names. */
  function copiedText(copied) {
    const said = clean(copied, project);
    return said.trim() || said === copied ? said : uploadsIn(fileIds(copied), project).map((u) => u.name).join('\n');
  }

  /** Files that wait for the editor to load. */
  let toPut = $state.raw([]);
  /** How many times files are being looked at, before they are in the text. */
  let looking = $state(0);
  const isAdding = $derived(looking > 0 || toPut.length > 0);
  let dragging = $state(false);
  /** @type {HTMLInputElement} */ let picker = $state();
  /** Another text: what is still being looked at belongs to the last one. */
  let added = 0;
  /** `place`: held for them in the rich surface. */
  async function add(list, place) {
    const text = added;
    // The text loads now, and is where you go on.
    if (!rich && mode === RICH && !unavailable && !isInText()) focus();
    looking++;
    const taken = await take(list, project).finally(() => looking--);
    if (text !== added) return taken.forEach((u) => u.stop());
    if (!taken.length || !editor) return;
    queue(taken);
    if (rich || plain) putHeld(place);
  }
  const queue = (uploads) => (toPut = [...toPut, ...uploads.map(({ id, name, isImage }) => ({ id, name, isImage }))]);
  /** Begin again with another text. Files that are not there yet belong to the old one, which `value` may not show. */
  export function startFrom(other) {
    added++;
    toPut = [];
    coming.forEach((u) => u.stop());
    value = other;
    begin();
  }
  /** Take `value` as a new text, even if it reads the same: undo brings nothing back from before. */
  export function begin() {
    takeOver();
    if (!waiting) source?.begin();
  }
  /** The text was sent: go on with `rest`, and with the files that were added since. */
  export async function goOn(rest) {
    const since = coming;
    value = rest;
    begin();
    if (!since.length) return;
    await tick();
    queue(since);
    putHeld();
  }
  function putHeld(place, focused = true) {
    if (!toPut.length) return;
    const now = toPut;
    toPut = [];
    if (rich) rich.insertFiles(now, place ?? (droppedAt ? rich.holdPlace(inWindow(droppedAt)) : undefined), focused);
    else source.insertFiles(now);
    droppedAt = null;
    flush();
  }
  const isText = (e) => !!e.target.closest?.('.text');
  function onpaste(e) {
    if (!project || !isText(e)) return;
    const list = pastedFiles(e.clipboardData);
    if (!list.length) return;
    e.preventDefault();
    e.stopPropagation();
    add(list);
  }
  /** Files over the editor, and nothing of its own that is moved. */
  const isDrop = (e) => !!project && holdsFiles(e.dataTransfer) && !rich?.isDragging;
  function ondragover(e) {
    if (!isDrop(e)) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = 'copy';
    dragging = true;
    rich?.aim(isText(e) ? { left: e.clientX, top: e.clientY } : null);
  }
  function ondrop(e) {
    if (!isDrop(e)) return;
    e.preventDefault();
    e.stopPropagation();
    stopDragging();
    if (!e.dataTransfer.files.length) return;
    if (standIn && isText(e)) droppedAt = fromCorner(e);
    add(e.dataTransfer.files, isText(e) ? rich?.holdPlace({ left: e.clientX, top: e.clientY }) : undefined);
  }
  function stopDragging() {
    dragging = false;
    rich?.aim(null);
  }
  /** Beside the editor, the browser would open the file in place of the page. */
  function besideIt(e) {
    if (e.defaultPrevented || !project || !holdsFiles(e.dataTransfer)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'none';
  }

  function show(id) {
    if (rich) rich.showFile(id);
    else source?.showFile(id);
  }
  function remove(id) {
    uploadOf(id, project)?.stop();
    if (rich) {
      flush();
      rich.removeFile(id);
      flush();
    } else if (source) source.change(withoutFiles(text, [id]));
    else write(withoutFiles(text, [id]));
  }
  async function bring(stranger) {
    try {
      await bringHere(stranger, project);
    } catch (e) {
      toast.error(`${stranger.name} wasn't uploaded. ${errorText(e)}`);
    }
  }

  // ---- the selected picture or file ------------------------------------------
  let within = $state(false);
  /** @type {'' | 'alt' | 'label'} */
  let asking = $state('');
  let blockSpot = $state.raw(null);
  let blockBar = $state();
  /** @type {HTMLElement} */ let top = $state();
  let topHeight = $state(0);
  /** How high the toolbar is (px). */
  export const barHeight = () => topHeight;
  function placeBar() {
    const at = within && format.block && rich?.blockRect();
    if (!at) return void (blockSpot = null);
    const { box, room } = at;
    const frame = editor.getBoundingClientRect();
    const seen = holder.getBoundingClientRect();
    // The toolbar stays in view on a page.
    const first = Math.max(seen.top, top.getBoundingClientRect().bottom);
    if (box.bottom < first + 8 || box.top > seen.bottom - 8) return void (blockSpot = null);
    const above = box.top - BAR_HEIGHT - 6;
    const bar = above >= first ? above : box.height > 3 * BAR_HEIGHT ? Math.max(box.top, first) + 6 : box.bottom + 6;
    blockSpot = {
      top: box.top - frame.top, left: box.left - frame.left, width: box.width, height: box.height, room,
      bar: { top: bar - frame.top, left: Math.max(4, Math.min(box.left - frame.left, frame.width - 280)) },
    };
  }
  const BAR_HEIGHT = 34;
  $effect(() => {
    void [format, width, within, text, uploads.map((u) => u.state)];
    // Once it is drawn.
    const frame = requestAnimationFrame(placeBar);
    return () => cancelAnimationFrame(frame);
  });
  function arrange(id, payload) {
    // A picture between paragraphs becomes a figure: about as large as it was.
    if (format.block.kind === 'image' && id === 'caption') payload = rich.fittingWidth();
    if (format.block.kind === 'image' && payload?.align && payload.align !== 'full') payload = { width: rich.fittingWidth(), ...payload };
    const chosen = document.activeElement;
    rich.run(id, payload);
    // The next change is made from the same place, unless the text is wanted now.
    if (['caption', 'removeBlock'].includes(id)) return;
    tick().then(() => (chosen?.isConnected && editor.contains(chosen) && !holder.contains(chosen) ? chosen : blockBar)?.focus());
  }
  function ask(what) {
    linking = false;
    spot = `left: ${Math.max(8, Math.min(blockSpot?.left ?? 8, width - 372))}px; top: ${(blockSpot?.bar.top ?? 40) + BAR_HEIGHT + 4}px`;
    asking = what;
  }

  // ---- saving while files are on their way -------------------------------------
  /** Saving was asked for and waits: how it goes on. @type {null | ((go: boolean) => void)} */
  let holding = $state.raw(null);
  /** How often it was asked for: each time says why again. */
  let times = $state(0);
  /**
   * Whether to save now. While files are on their way it waits for them, says
   * so, and lets the person decide; false if they want to go on writing, or
   * if a save waits already.
   */
  export async function ready() {
    flush();
    times++;
    if (holding) return false;
    // Chosen a moment ago, and not in the text yet.
    while (isAdding && editor) await new Promise((done) => setTimeout(done, 20));
    if (holding || !editor) return false;
    if (!coming.length) return true;
    return new Promise((resolve) => (holding = resolve));
  }
  function settleSave(go) {
    const resolve = holding;
    holding = null;
    resolve?.(go);
  }
  $effect(() => {
    if (!holding || coming.length) return;
    untrack(() => {
      publish();
      settleSave(true);
    });
  });
  /** Whether files of this text are not there yet. */
  export const isWaiting = () => isLosing;
  /** For HeldSave.svelte. */
  export const held = () =>
    holding && {
      missing: coming,
      saveLabel,
      times,
      // Without them in the text nothing is missing, and saving goes on.
      skip: () => coming.forEach((u) => remove(u.id)),
      stay: () => (settleSave(false), focus()),
    };

  function selected(next, how) {
    format = next;
    if (!rich) return;
    suggest.check(rich.focused ? rich.textBeforeCaret() : null, how, rich.caret);
    if (suggest.current) placeList();
    else fromMenu = false;
  }
  const placeList = () => (spot = besideCaret(suggest.room));
  const besideCaret = (room) => underCaret(rich.caretRect(), editor.getBoundingClientRect(), room);

  // What the field says about itself, and who is a chip, change without typing.
  $effect(() => {
    void [field, suggest.open, suggest.current?.active, project];
    rich?.refreshAttributes();
  });
  const names = $derived(project ? mentionNames(text) : []);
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
      focus();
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
      startsPlain = !text;
      mode = RICH;
    }
    rememberMode(mode);
    tick().then(focus);
  }

  function cancel() {
    flush();
    oncancel();
  }

  async function save() {
    flush();
    // Nothing to wait for: at once.
    if (!hideActions && (holding || isLosing) && !(await ready())) return;
    onsave?.(value);
  }

  function onkey(e) {
    if (suggest.key(e)) return true;
    if (e.isComposing) return false;
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      flush();
      if (!writesPaused()) save();
    } else if (e.key === 'Escape' && holding) {
      e.preventDefault();
      e.stopPropagation();
      settleSave(false);
    } else if (e.key === 'Escape') {
      if (!oncancel) return flush(), false;
      e.preventDefault();
      e.stopPropagation();
      cancel();
    } else if (e.key === 'F10' && e.altKey) {
      e.preventDefault();
      (blockSpot ? blockBar : toolbar)?.focus();
    } else if (e.key === 'Tab' && !e.shiftKey && blockSpot && blockBar) {
      e.preventDefault();
      blockBar.focus();
    } else return false;
    return true;
  }

  const aheadText = () => ahead.map((next) => next.pasted ?? next).join('');
  /** Keys while the reading view stands in for the rich surface. */
  function keepTyping(e) {
    if (onkey(e)) return;
    const text = typedText(e);
    if (text === null && !(ahead.length && e.key === 'Backspace')) return;
    // Not for the page's shortcuts either.
    e.preventDefault();
    e.stopPropagation();
    if (text !== null) return void ahead.push(text);
    const last = ahead.pop();
    const left = last.pasted && [...last.pasted].slice(0, -1).join('');
    if (left) ahead.push({ pasted: left });
  }
  function keepPasted(e) {
    const pasted = e.clipboardData.getData('text/plain').replace(/\r\n?/g, '\n');
    if (pasted) ahead.push({ pasted });
  }
  function keepPlace(e) {
    if (!ahead.length) clicked = fromCorner(e);
  }

  /** Focus the text, with the caret at the end. */
  export function focus() {
    if (rich) rich.focus();
    else (plain ? source : standIn)?.focus();
  }
  /** Type text at the caret. */
  export function insertText(text) {
    if (rich) rich.type(text);
    else if (plain) source?.insertText(text);
    else ahead.push(...text);
  }

  $effect(() => {
    if (untrack(() => autofocus)) untrack(focus);
  });
</script>

<svelte:window onpagehide={flush} onscroll={placeBar} ondragover={besideIt} ondrop={besideIt} />

<div
  bind:this={editor}
  bind:clientWidth={width}
  class="editor"
  class:invalid={!!error}
  class:dragging
  role="group"
  aria-label={label}
  style:--rows={minRows}
  oncompositionstart={() => (composing = true)}
  oncompositionend={composed}
  onfocusin={() => ((within = true), mode === RICH && phase === 'idle' && load())}
  onfocusout={(e) => !editor.contains(e.relatedTarget) && ((within = false), composed())}
  onpastecapture={onpaste}
  ondragovercapture={ondragover}
  ondropcapture={ondrop}
  ondragleave={(e) => !editor.contains(e.relatedTarget) && stopDragging()}
  onpointerenter={() => mode === RICH && phase === 'idle' && import('./rich.js').catch(() => {})}
>
  <!-- Tab leads to the text first. From there, the bar is one step back (or Alt+F10). -->
  <div class="bar stays" bind:this={top} bind:offsetHeight={topHeight}>
    {#if mode === RICH && !unavailable}
      <Toolbar bind:this={toolbar} {format} narrow={width < 520} reachable={within} controls="{uid}-text" onaction={act} onleave={() => (rich ? rich.focus('here') : focus())} />
    {:else}
      <span class="hint" role="status">{unavailable ?? `Markdown${project ? ' · @ to mention' : ''} · [[ to link a page`}</span>
    {/if}
    <span class="mode">
      {#if project}
        <IconButton icon="paperclip" size="sm" label="Add images or files" tabindex={within ? 0 : -1} placement="bottom-end" onclick={() => picker.click()} />
        <input bind:this={picker} type="file" multiple hidden onchange={() => (add([...picker.files]), (picker.value = ''))} />
      {/if}
      <IconButton
        icon="braces"
        size="sm"
        label={unavailable ? 'Try the rich editor again' : 'Edit as Markdown'}
        pressed={unavailable ? undefined : mode === 'source'}
        placement="bottom-end"
        tabindex={within ? 0 : -1}
        onclick={() => (unavailable ? load() : switchMode())}
      />
    </span>
  </div>

  {#if plain}
    <div class="text" class:as-rich={mode === RICH && !unavailable}>
      <SourceArea bind:this={source} bind:value={() => text, write} id="{uid}-text" rows={minRows} {project} {placeholder} {field} {onkey} outside={copiedText} />
    </div>
  {:else if phase !== 'ready'}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (it takes the typing until the editor is there) -->
    <div class="text pad" tabindex="0" role="textbox" aria-multiline="true" aria-busy="true" {...field} bind:this={standIn} onkeydown={keepTyping} onpaste={keepPasted} onclick={keepPlace}>
      <Markdown {project} source={value} still />
    </div>
  {/if}
  {#if mode === RICH}
    <div
      class="text rich"
      hidden={phase !== 'ready'}
      bind:this={holder}
      onfocusout={() => (flush(), setTimeout(() => !rich?.focused && suggest.close(), 150))}
      onscroll={() => (placeBar(), suggest.current && placeList())}
      onloadcapture={placeBar}
    ></div>
    {#if phase === 'ready'}
      {#if format.empty}<p class="placeholder" aria-hidden="true">{placeholder}</p>{/if}
      <SuggestList {suggest} style={spot} caret={rich.caretRect} />
      {#if linking}
        <LinkPanel
          href={format.href}
          style={spot}
          onset={(href) => ((linking = false), rich.setLink(href))}
          onclose={() => ((linking = false), rich?.focus('here'))}
        />
      {/if}
      {#if blockSpot && format.block}
        <BlockBar bind:this={blockBar} block={format.block} spot={blockSpot} onaction={arrange} onask={ask} onleave={() => rich?.focus('here')} />
      {/if}
      {#if asking && format.block}
        <FieldPanel
          {...asking === 'alt'
            ? { title: 'Alt text', label: 'What the picture shows', hint: 'For people who cannot see it. Leave it empty if it adds nothing to the text.' }
            : { title: 'Name of the file', label: 'Name', problem: 'Enter a name.', read: (name) => name.trim() || null }}
          value={format.block[asking]}
          action="Set"
          style={spot}
          onset={(said) => (arrange('set', { [asking]: said }), (asking = ''))}
          onclose={() => ((asking = ''), rich?.focus('here'))}
        />
      {/if}
    {/if}
  {/if}

  {#if dragging}<p class="drop" class:aims={phase === 'ready'} aria-hidden="true">Drop files to add them</p>{/if}

  {#if uploads.length || strangers.length}
    <UploadList {uploads} {strangers} onshow={show} onremove={remove} onbring={bring} />
  {/if}
  {#if error}<p class="error" id="{uid}-err" role="alert">{error}</p>{/if}
  {#if !hideActions}
    <div class="actions">
      {#if writesPaused()}<PausedNote />{:else}<span class="keys"><Kbd keys="mod+enter" subtle /> to {saveLabel.toLowerCase()}</span>{/if}
      {#if oncancel}<Button size="sm" variant="ghost" onclick={cancel}>Cancel</Button>{/if}
      <Button size="sm" variant="primary" loading={saving} disabled={writesPaused()} onclick={save}>{saveLabel}</Button>
      <HeldSave held={held()} />
    </div>
  {/if}
</div>

<style>
  .editor {
    position: relative;
    /* A long name must not widen what this stands in. */
    min-width: 0;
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
    display: flex;
    margin-left: auto;
  }
  .editor.dragging {
    border-color: var(--accent);
  }
  .drop {
    position: absolute;
    inset: 37px 0 0;
    z-index: 5;
    display: flex;
    align-items: flex-end;
    justify-content: center;
    margin: 0;
    padding: var(--space-3);
    border-radius: 0 0 var(--radius-md) var(--radius-md);
    outline: 2px dashed var(--accent);
    outline-offset: -4px;
    background: color-mix(in srgb, var(--accent-soft) 55%, transparent);
    color: var(--accent-soft-text);
    font-weight: var(--weight-medium);
    pointer-events: none;
  }
  /* The line in the text shows the place: the text stays clear. */
  .drop.aims {
    background: none;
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
    flex-wrap: wrap;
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
