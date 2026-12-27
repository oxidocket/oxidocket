<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Write a page: a new one, or the title and text of one that exists. What
  // you type is kept in this tab until it is saved or discarded.
  import '../styles/page.css';
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import ConflictNote from '../components/ConflictNote.svelte';
  import Icon from '../components/Icon.svelte';
  import Kbd from '../components/Kbd.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import RichEditor from '../editor/RichEditor.svelte';
  import HeldSave from '../uploads/HeldSave.svelte';
  import { wentAlong } from '../uploads/uploads.svelte.js';
  import { api } from '../lib/api.js';
  import { fileIds, movedFiles, replaceIds } from '../lib/attachments.js';
  import { STILL_UNSAVED, loadSent } from '../lib/drafts.js';
  import { clearPageDraft, loadPageDraft, newPageKey, savePageDraft } from '../lib/pages/drafts.js';
  import { baseFrom, changedFields, clashes, rebase, savePage } from '../lib/pages/edit.js';
  import { pagesHref, shortIdIn } from '../lib/pages/paths.js';
  import { goToPlace } from '../lib/pages/place.js';
  import { cover } from '../lib/reveal.js';
  import { succeed, typeInto } from '../lib/typeInto.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { errorText, failToast } from '../state/issues.svelte.js';
  import { askDiscard, guardUnsaved } from '../state/leaveGuard.js';
  import { liveState } from '../state/live.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { onItsWay, sendNew, takeAnswers } from '../state/outbox.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { sendOnce } from '../state/sendOnce.js';
  import { session } from '../state/session.svelte.js';
  import { saved, toast } from '../state/toasts.svelte.js';
  import { pageUi } from './actions.svelte.js';
  import PageText from './PageText.svelte';

  /** Without `open` it writes a new page, inside `parent` or after `after` (entries of the tree).
   * `oncreated`: the page exists now, and writing goes on; `open` follows.
   * @type {{ home: import('./home.svelte.js').Home, open?: import('../state/openPage.svelte.js').OpenPage | null, parent?: any, after?: any, oncreated?: (page: any) => void }} */
  let { home, open = null, parent = null, after = null, oncreated } = $props();

  /** Where it is noted that a new page was sent. */
  const SENT = 'page-sent';
  const EMPTY = { version: 0, title: '', body: '' };
  let key = untrack(() => open?.page.short_id ?? newPageKey(home.ref));
  /** What a new page became, when writing went on while it was created, until it is `open`. */
  let created = $state.raw(null);
  const page = $derived(open ? open.page : created);
  const adopt = (p) => (open ? open.adopt(p) : (created = p));

  const kept = loadPageDraft(key);
  let base = $state.raw(kept?.base ?? (untrack(() => (open ? baseFrom(open.page) : EMPTY))));
  let title = $state(untrack(() => kept?.title ?? base.title));
  let body = $state(untrack(() => kept?.body ?? base.body));
  let restored = $state(!!kept);
  let updating = $state(false);
  /** A new page on its way: from here, or from an earlier visit. */
  const outgoing = `page ${key}`;
  const saving = $derived(updating || onItsWay(outgoing) !== null);
  let titleError = $state('');
  let showTheirs = $state(false);
  let atTop = $state(untrack(() => !parent && !after));
  /** Discarded: from here on nothing is a draft. */
  let discarded = $state(false);
  /** @type {HTMLTextAreaElement} */ let titleField = $state();
  /** @type {RichEditor} */ let editor = $state();
  /** @type {HTMLElement} */ let writing = $state();

  const draft = $derived({ title, body });

  // Someone else saved meanwhile. It matters only where both changed the same.
  const theirs = $derived(page && page.version > base.version ? page : null);
  const both = $derived(theirs && !discarded ? clashes(base, draft, theirs) : []);
  const by = $derived(theirs?.updated_by ? theirs.updated_by.display_name || theirs.updated_by.username : null);
  // Saved from an earlier visit: nothing here is unsaved any more.
  $effect(() => {
    if (theirs && !updating && !changed(baseFrom(theirs), draft)) base = baseFrom(theirs);
  });
  // Moved to another project: its files went along. They keep their ids, but for those that
  // something else names, too: these were copied, and then nothing else is new in the text.
  // Before the editor hears of the project (its effects run before ours): a file that it
  // does not know there is uploaded again.
  $effect.pre(() => {
    if (!page) return;
    const ids = theirs && movedFiles(base.body, theirs.body);
    const saved = fileIds(page.body).map((id) => /** @type {[string, string]} */ ([id, id]));
    // A personal space has no key.
    const project = page.project.key ?? page.project.id;
    untrack(() => {
      wentAlong(new Map([...saved, ...(ids ?? [])]), project);
      if (!ids) return;
      editor?.moveFiles(ids);
      base = { ...base, body: theirs.body };
      body = replaceIds(body, ids);
    });
  });
  const place = $derived(atTop ? null : (parent ?? (after?.parent_id ? home.store.tree.byId.get(after.parent_id) : null)));

  const changed = (from, to) => Object.keys(changedFields(from, to)).length > 0;
  function keep(text = body) {
    if (discarded) return;
    if (changed(base, { title, body: text })) savePageDraft(key, { title, body: text }, base);
    else clearPageDraft(key);
  }
  /** What is on the screen, down to the last key: the editor hands its text over after a pause. */
  function settle() {
    editor?.flush();
    return { title, body };
  }

  $effect(() => {
    void [title, body, base];
    keep();
  });
  // The effect above does not run any more when the screen goes away; the
  // editor hands its last words to `ondraft`, whatever takes us out of here.
  let gone = false;
  onDestroy(() => (gone = true));
  // Only known on the way out: a word may still be on its way from the editor.
  const unsaved = () => !discarded && (changed(base, settle()) || !!editor?.isWaiting());
  $effect(() => guardUnsaved(page ? 'Your changes to this page are not saved yet.' : 'This page is not saved yet.', unsaved));

  onMount(() => {
    // An existing page is opened for its text, a new one starts with its title.
    titleField?.focus();
    titleField?.setSelectionRange(title.length, title.length);
    const { place: at } = pageUi;
    pageUi.place = null;
    if (at) return openAt(at);
  });
  /** Open at the paragraph someone was reading, with the caret in it, as soon
   * as the text is there, unless they are doing something else by then. */
  function openAt(at) {
    let frame = 0;
    const until = Date.now() + 3000;
    const stop = () => {
      cancelAnimationFrame(frame);
      ['wheel', 'touchstart', 'keydown', 'pointerdown'].forEach((t) => removeEventListener(t, stop, true));
    };
    const look = () => {
      // The text as it is shown until the editor is loaded, then the editor.
      const surface = writing?.querySelector('.rich:not([hidden]) .ProseMirror');
      const block = goToPlace(surface ?? writing?.querySelector('.markdown'), at);
      if (surface && block) {
        surface.focus({ preventScroll: true });
        // The bars may cover where that paragraph starts: then the next one.
        const covered = writing.querySelector('.editor > .bar').getBoundingClientRect().bottom;
        const seen = [...surface.children].slice([...surface.children].indexOf(block)).find((b) => b.getBoundingClientRect().top >= covered);
        getSelection()?.collapse(seen ?? block, 0);
        goToPlace(surface, at);
        return stop();
      }
      // Markdown as such has no paragraphs: about as far down.
      const source = writing?.querySelector('textarea');
      if (source?.value && source.offsetParent) {
        const box = source.getBoundingClientRect();
        scrollBy({ top: box.top + (at.index / at.of) * box.height - at.y, behavior: 'instant' });
        return stop();
      }
      if (Date.now() < until) frame = requestAnimationFrame(look);
      else stop();
    };
    ['wheel', 'touchstart', 'keydown', 'pointerdown'].forEach((t) => addEventListener(t, stop, true));
    frame = requestAnimationFrame(look);
    return stop;
  }

  // Our bar and the toolbar stay over the text, with a little air below them.
  let barHeight = $state(0);
  $effect(() => cover(barHeight + (editor?.barHeight() ?? 0) + 8));

  // The title grows with its text.
  $effect(() => {
    void title;
    if (!titleField) return;
    titleField.style.height = 'auto';
    titleField.style.height = `${titleField.scrollHeight}px`;
  });

  // Back to the page, rather than the same page once more on top of it.
  const leave = (href) => {
    const id = shortIdIn(href);
    const same = (from) => (id ? shortIdIn(from.split(/[?#]/)[0]) === id : from.split('#')[0] === href) && !/[?&]view=/.test(from);
    navigate(href, { replace: true, force: true, backIf: same });
  };

  // A title that was thrown away, or that someone else wrote: undo must not
  // mix it with the one before, and only a new field forgets that.
  let titles = $state(0);
  /** @type {((field: HTMLTextAreaElement) => void) | null} */
  let takeOver = null;
  function retitle(next) {
    takeOver = succeed(titleField, next);
    title = next;
    titles++;
  }
  /** Go on from another version; a title is not trimmed under the caret. */
  function goOn(next, typed) {
    base = next.base;
    if (next.draft.title !== typed.title.trim()) retitle(next.draft.title);
    ({ body } = next.draft);
    keep();
  }

  /** `sent` is saved now, as `now`. What was written since is not: then we stay. */
  function done(now, sent, toastFor) {
    if (gone) {
      // Someone left while it was being saved. What is kept may be newer.
      const left = loadPageDraft(key);
      if (left && left.title === sent.title && left.body === sent.body) clearPageDraft(key);
      return void saved(now.title, toastFor);
    }
    const typed = settle();
    const from = { ...sent, title: sent.title.trim(), version: now.version };
    const more = changed(from, typed) || !!editor?.isWaiting();
    goOn(rebase(from, typed, now), typed);
    restored = false;
    if (!more) {
      saved(now.title, toastFor);
      return leave(now.path);
    }
    // No Undo: it would take away the ground under what is being written.
    saved(now.title, { verb: toastFor.verb, detail: STILL_UNSAVED });
    if (!open) oncreated?.(now);
  }

  async function save() {
    if (saving || writesPaused()) return;
    if (!settle().title.trim()) {
      titleError = 'Give the page a title.';
      return void titleField?.focus();
    }
    // Files on their way: the editor says so, and lets people decide.
    if (editor && !(await editor.ready())) return;
    if (saving || gone) return;
    const now = settle();
    updating = true;
    const name = page?.title;
    try {
      await (page ? update(now) : create(now));
    } catch (e) {
      if (e?.fieldErrors?.title) titleError = errorText({ fieldErrors: { title: e.fieldErrors.title } });
      else if (!name && loadSent(key, SENT)) toast.error('The server did not answer, so the page may or may not be there. If you create it again, we check first.', gone ? undefined : { action: { label: 'Try again', run: save } });
      else failToast(name ? `${name} wasn't saved` : "The page wasn't created", e, gone ? undefined : save);
    } finally {
      updating = false;
    }
  }

  async function update(now) {
    const before = page;
    const { id } = before;
    const patch = (changes) => api.patch(`/pages/${id}`, changes);
    const from = base;
    const { page: next, clash } = await savePage(patch, from, now);
    if (clash) {
      if (gone) return void toast.error(`${clash.title} wasn't saved: someone else changed it too. What you wrote is kept in this tab.`);
      adopt(clash);
      showTheirs = true;
      return;
    }
    if (!next) return leave(before.path);
    if (page?.id === id) adopt(next);
    const old = Object.fromEntries(Object.keys(changedFields(from, now)).map((f) => [f, from[f]]));
    // The editor is gone by the time someone presses Undo.
    const shown = open;
    const undo = async () => {
      const back = await patch({ version: next.version, ...old });
      if (shown?.page?.id === id) shown.adopt(back);
    };
    done(next, now, { undo });
  }

  async function create(now) {
    const { ref, store } = home;
    const under = place?.id ?? null;
    const path = `/projects/${encodeURIComponent(ref)}/pages`;
    const text = { title: now.title.trim(), body: now.body };
    /** What was sent, if it arrived: a page of mine with this text. */
    async function find({ since }, patiently) {
      const isRecent = (at) => Date.parse(at) >= since;
      for (const n of await api.get(path, patiently())) {
        if (n.title !== text.title || !isRecent(n.updated_at)) continue;
        const p = await api.get(`/pages/${n.id}`, patiently());
        if (p.created_by?.id === session.user?.id && isRecent(p.created_at) && p.body === text.body) return p;
      }
      return null;
    }
    const send = (options) => api.post(path, { ...text, parent_id: under, ...(after && !atTop ? { after_id: after.id } : {}) }, options);
    const request = () => sendOnce(key, SENT, JSON.stringify(text), { find, send });
    // It belongs in the tree, whoever is looking.
    const made = async () => {
      const next = await request();
      if (under) store.toggle(under, true);
      if (liveState.status !== 'live') store.load({ force: true });
      return next;
    };
    await sendNew(outgoing, now, made, (next) => done(next, now, createdToast(next, store)));
  }
  function createdToast(next, store) {
    const undo = async () => {
      await api.delete(`/pages/${next.id}`);
      if (liveState.status !== 'live') store.load({ force: true });
    };
    return { verb: 'created', undo };
  }
  // The editor that shows the draft now takes the answer, whichever sent it.
  $effect(() => {
    if (untrack(() => page)) return;
    return takeAnswers(outgoing, (next, sent) => {
      clearPageDraft(key);
      key = next.short_id;
      created = next;
      done(next, sent, createdToast(next, home.store));
    });
  });

  async function cancel() {
    const files = editor?.missing() ?? [];
    if ((changed(base, settle()) || files.length) && !(await askDiscard({ title: page ? undefined : 'Discard this page?', sent: saving, files }))) return void editor?.focus();
    discarded = true;
    clearPageDraft(key);
    leave(page ? page.path : place ? backTo(place) : pagesHref(home.base));
  }
  const backTo = (node) => `/p/${node.short_id}`;

  async function startOver() {
    // The button is gone when the dialog closes, unless the draft is kept.
    const returnFocus = () => (restored ? null : writing?.querySelector('.rich:not([hidden]) .ProseMirror, textarea'));
    const yes = await confirmAction({ title: 'Discard your draft?', body: 'What you wrote will be gone.', confirmLabel: 'Discard', cancelLabel: 'Keep it', danger: true, returnFocus });
    if (!yes) return;
    base = page ? baseFrom(page) : EMPTY;
    retitle(base.title);
    ({ body } = base);
    editor?.startFrom(body);
    restored = false;
    editor?.focus();
  }

  function resolve(drop) {
    const typed = settle();
    goOn(rebase(base, typed, theirs, drop), typed);
    showTheirs = false;
    // The buttons are gone: back to the text, ready to save.
    tick().then(() => editor?.focus());
  }

  function onKey(e) {
    if (e.defaultPrevented || e.isComposing) return;
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      save();
    } else if (e.key === 'Escape' && !e.target.closest?.('[role="menu"], [popover]')) {
      e.preventDefault();
      if (editor?.held()) editor.held().stay();
      else cancel();
    }
  }
  /** A title is one line, and what is pasted can be undone. */
  function onTitlePaste(e) {
    const text = e.clipboardData.getData('text/plain');
    if (!/[\r\n]/.test(text)) return;
    e.preventDefault();
    typeInto(titleField, text.trim().replace(/[\r\n]+/g, ' '));
  }
  function onTitleKey(e) {
    // A title is one line; Enter goes on to the text.
    if (e.key !== 'Enter' || e.metaKey || e.ctrlKey || e.isComposing) return;
    e.preventDefault();
    editor?.focus();
  }

  $effect(() =>
    registerCommands([
      { id: 'page-save', title: page ? 'Save page' : 'Create page', group: 'Writing', keys: 'mod+enter', bind: false, icon: 'check', run: save },
      { id: 'page-cancel', title: 'Stop without saving', group: 'Writing', keys: 'escape', bind: false, icon: 'x', run: cancel },
    ]),
  );
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Cmd+Enter and Esc work in the whole form) -->
<form class="editing" aria-label={page ? 'Edit page' : 'New page'} onsubmit={(e) => (e.preventDefault(), save())} onkeydown={onKey} style:--bar="{barHeight - 1}px">
  <div class="bar stays" bind:offsetHeight={barHeight}>
    <h1 class="what" tabindex="-1">{page ? 'Editing' : 'New page'}</h1>
    {#if !page && (parent || after)}
      <p class="place">
        {#if place}in {place.title}{:else}at the top level{/if}
        {#if place && parent}<Button size="sm" variant="ghost" onclick={() => (atTop = true)}>Put it at the top level</Button>{/if}
      </p>
    {/if}
    <span class="gap"></span>
    {#if writesPaused()}<PausedNote />{:else}<span class="keys"><Kbd keys="mod+enter" subtle /> to {page ? 'save' : 'create'}</span>{/if}
    <Button variant="ghost" onclick={cancel}>Cancel</Button>
    <Button type="submit" variant="primary" loading={saving} disabled={writesPaused()}>{page ? 'Save' : 'Create'}</Button>
    <HeldSave held={editor?.held() ?? null} />
  </div>

  {#if both.length}
    <div class="conflict-note"><ConflictNote {by} bind:open={showTheirs} onkeep={() => resolve([])} ontake={() => resolve(both)}>
      {#if both.includes('title')}<p class="their-title" dir="auto">{theirs.title}</p>{/if}
      {#if both.includes('body')}<PageText source={theirs.body} project={home.project} links={false} />{/if}
    </ConflictNote></div>
  {:else if restored}
    <p class="restored" role="status"><Icon name="refresh" size={14} />Restored your unsaved draft. <Button size="sm" variant="ghost" onclick={startOver}>Discard it</Button></p>
  {/if}

  {#key titles}
  <textarea
    class="title"
    rows="1"
    maxlength="255"
    placeholder="Title"
    aria-label="Title"
    dir="auto"
    aria-invalid={titleError ? 'true' : undefined}
    aria-describedby={titleError ? 'page-title-error' : undefined}
    bind:this={titleField}
    {@attach (node) => (takeOver?.(node), void (takeOver = null))}
    bind:value={() => title, (v) => ((title = v.replace(/[\r\n]+/g, ' ')), (titleError = ''), keep())}
    onkeydown={onTitleKey}
    onpaste={onTitlePaste}
  ></textarea>
  {/key}
  {#if titleError}<p class="error" id="page-title-error" role="alert">{titleError}</p>{/if}

  <div class="page-text writing" bind:this={writing}>
    <RichEditor bind:this={editor} bind:value={body} ondraft={keep} label="Text of the page" placeholder="Write something…" project={home.project} minRows={14} saveLabel={page ? 'Save' : 'Create'} hideActions {saving} onsave={save} oncancel={cancel} />
  </div>
</form>

<style>
  .editing {
    max-width: 43rem;
  }
  .bar {
    position: sticky;
    top: var(--topbar-height);
    z-index: 3;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: calc(-1 * var(--space-3)) 0 var(--space-1);
    padding: var(--space-3) 0;
    background: var(--bg);
  }
  /* A save that waits says why in a line of its own. */
  .bar:has(> :global(.hold)) {
    flex-wrap: wrap;
  }
  .bar :global(.hold) {
    scroll-margin-top: calc(-1 * var(--covered, 0px));
  }
  .what {
    font-family: var(--font-sans);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    letter-spacing: 0;
    white-space: nowrap;
  }
  .what:focus {
    outline: none;
  }
  .place {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    margin: 0;
    overflow: hidden;
    color: var(--text-muted);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .gap {
    flex: 1;
  }
  .keys {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    margin-right: var(--space-2);
    color: var(--text-muted);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  .title {
    display: block;
    width: 100%;
    margin: 0 0 var(--space-3);
    padding: 0;
    overflow: hidden;
    border: 0;
    outline: 0;
    background: none;
    color: var(--text);
    font-family: var(--font-display);
    font-size: 2.375rem;
    font-weight: var(--weight-bold);
    letter-spacing: -0.03em;
    line-height: 1.12;
    resize: none;
  }
  .title::placeholder {
    color: var(--text-faint);
  }
  .error {
    margin: calc(-1 * var(--space-1)) 0 var(--space-4);
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .restored {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0 0 var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .conflict-note {
    margin-bottom: var(--space-5);
  }
  .their-title {
    margin: 0;
    font-family: var(--font-display);
    font-size: var(--text-xl);
    font-weight: var(--weight-bold);
  }
  /* The frame stands outside the column, so the text is where it was read. */
  .writing {
    margin-inline: calc(-1 * var(--space-6) - 1px);
  }
  /* The page scrolls, not a box inside it; the toolbar stays in reach. */
  .writing :global(:is(.rich, .pad)) {
    max-height: none;
    overflow: visible;
  }
  .writing :global(.editor > .bar) {
    position: sticky;
    top: calc(var(--topbar-height) + var(--bar));
    z-index: 2;
  }
  .writing :global(:is(h1, h2, h3, h4, h5, h6)) {
    scroll-margin-top: 0;
  }
  /* Each paragraph runs in its own direction, as when it is read. */
  .writing :global(.ProseMirror > *) {
    text-align: start;
    unicode-bidi: plaintext;
  }
  .writing :global(:is(.ProseMirror, .pad)) {
    max-width: none;
    padding: var(--space-5) var(--space-6);
  }
  /* The plain field an empty text starts in: nothing moves when it turns rich. */
  .writing :global(.as-rich textarea) {
    padding: var(--space-5) var(--space-6);
    font-size: var(--text-lg);
    line-height: 1.7;
  }
  .writing :global(.placeholder) {
    padding: var(--space-5) var(--space-6);
    font-size: var(--text-lg);
    line-height: 1.7;
  }
  @media (max-width: 560px) {
    .title {
      font-size: 1.75rem;
    }
    .keys {
      display: none;
    }
    /* From edge to edge: the text keeps its place here, too. */
    .bar {
      margin-inline: calc(-1 * var(--space-4));
      padding-inline: var(--space-4);
    }
    .writing {
      margin-inline: calc(-1 * var(--space-4));
    }
    .writing :global(.editor) {
      border-inline: 0;
      border-radius: 0;
    }
    .writing :global(:is(.ProseMirror, .pad, .placeholder, .as-rich textarea)) {
      padding: var(--space-4);
    }
  }
</style>
