<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Write a page: a new one, or the title and text of one that exists. What
  // you type is kept in this tab until it is saved or discarded.
  import '../styles/page.css';
  import { onMount, tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import ConflictNote from '../components/ConflictNote.svelte';
  import Icon from '../components/Icon.svelte';
  import Kbd from '../components/Kbd.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import RichEditor from '../editor/RichEditor.svelte';
  import { api } from '../lib/api.js';
  import { clearBasedDraft, loadBasedDraft, saveBasedDraft } from '../lib/drafts.js';
  import { baseFrom, changedFields, clashes, rebase, savePage } from '../lib/pages/edit.js';
  import { pagesHref } from '../lib/pages/paths.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { errorText, failToast } from '../state/issues.svelte.js';
  import { guardUnsaved } from '../state/leaveGuard.js';
  import { liveState } from '../state/live.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { saved } from '../state/toasts.svelte.js';
  import PageText from './PageText.svelte';

  /** Without `open` it writes a new page, inside `parent` or after `after` (entries of the tree).
   * @type {{ home: import('./home.svelte.js').Home, open?: import('../state/openPage.svelte.js').OpenPage | null, parent?: any, after?: any }} */
  let { home, open = null, parent = null, after = null } = $props();

  const EMPTY = { version: 0, title: '', body: '' };
  const FIELD = 'page';
  const key = untrack(() => open?.page.short_id ?? `new-${home.ref}`);

  const kept = readDraft();
  let base = $state.raw(kept?.base ?? (untrack(() => (open ? baseFrom(open.page) : EMPTY))));
  let title = $state(untrack(() => kept?.title ?? base.title));
  let body = $state(untrack(() => kept?.body ?? base.body));
  let restored = $state(!!kept);
  let saving = $state(false);
  let titleError = $state('');
  let showTheirs = $state(false);
  let atTop = $state(untrack(() => !parent && !after));
  /** Saved or discarded: from here on nothing is a draft. */
  let closed = $state(false);
  /** @type {HTMLTextAreaElement} */ let titleField = $state();
  /** @type {RichEditor} */ let editor = $state();

  const draft = $derived({ title, body });
  const dirty = $derived(!closed && Object.keys(changedFields(base, draft)).length > 0);

  // Someone else saved meanwhile. It matters only where both changed the same.
  const theirs = $derived(open?.page && open.page.version > base.version ? open.page : null);
  const both = $derived(theirs && !closed ? clashes(base, draft, theirs) : []);
  const by = $derived(theirs?.updated_by ? theirs.updated_by.display_name || theirs.updated_by.username : null);
  const place = $derived(atTop ? null : (parent ?? (after?.parent_id ? home.store.tree.byId.get(after.parent_id) : null)));

  function readDraft() {
    const found = loadBasedDraft(key, FIELD);
    if (!found) return null;
    try {
      return { ...JSON.parse(found.text), base: found.base };
    } catch {
      return null;
    }
  }
  function keep() {
    if (closed) return;
    if (Object.keys(changedFields(base, { title, body })).length) saveBasedDraft(key, FIELD, JSON.stringify({ title, body }), base);
    else clearBasedDraft(key, FIELD);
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
  // Leaving in the middle of a word still keeps it.
  $effect(() => {
    const ed = editor;
    const leave = () => {
      ed?.flush();
      keep();
    };
    addEventListener('pagehide', leave);
    return () => {
      removeEventListener('pagehide', leave);
      untrack(leave);
    };
  });
  $effect(() => {
    if (dirty) return guardUnsaved(open ? 'Your changes to this page are not saved yet.' : 'This page is not saved yet.');
  });

  onMount(() => {
    // An existing page is opened for its text, a new one starts with its title.
    titleField?.focus();
    titleField?.setSelectionRange(title.length, title.length);
  });

  // The title grows with its text.
  $effect(() => {
    void title;
    if (!titleField) return;
    titleField.style.height = 'auto';
    titleField.style.height = `${titleField.scrollHeight}px`;
  });

  function leave(href) {
    closed = true;
    clearBasedDraft(key, FIELD);
    navigate(href, { replace: true, force: true });
  }

  async function save() {
    if (saving || writesPaused()) return;
    const now = settle();
    if (!now.title.trim()) {
      titleError = 'Give the page a title.';
      return void titleField?.focus();
    }
    saving = true;
    try {
      await (open ? update(now) : create(now));
    } catch (e) {
      if (e?.fieldErrors?.title) titleError = errorText({ fieldErrors: { title: e.fieldErrors.title } });
      else failToast(open ? `${open.page?.title ?? 'The page'} wasn't saved` : "The page wasn't created", e, save);
    } finally {
      saving = false;
    }
  }

  async function update(now) {
    const { id } = open.page;
    const patch = (changes) => api.patch(`/pages/${id}`, changes);
    const before = base;
    const { page, clash } = await savePage(patch, base, now);
    if (clash) {
      open.adopt(clash);
      showTheirs = true;
      return;
    }
    if (page) {
      open.adopt(page);
      const old = Object.fromEntries(Object.keys(changedFields(before, now)).map((f) => [f, before[f]]));
      const undo = async () => {
        const back = await patch({ version: page.version, ...old });
        if (open.page?.id === id) open.adopt(back);
      };
      saved(page.title, { undo });
    }
    leave(open.page.path);
  }

  async function create(now) {
    const page = await api.post(`/projects/${encodeURIComponent(home.ref)}/pages`, {
      title: now.title.trim(),
      body: now.body,
      parent_id: place?.id ?? null,
      ...(after && !atTop ? { after_id: after.id } : {}),
    });
    if (place) home.store.toggle(place.id, true);
    if (liveState.status !== 'live') home.store.load({ force: true });
    const { store } = home;
    const undo = async () => {
      await api.delete(`/pages/${page.id}`);
      if (liveState.status !== 'live') store.load({ force: true });
    };
    saved(page.title, { verb: 'created', undo });
    leave(page.path);
  }

  async function cancel() {
    const now = settle();
    if (Object.keys(changedFields(base, now)).length) {
      const yes = await confirmAction({
        title: open ? 'Discard your changes?' : 'Discard this page?',
        body: 'What you wrote will be gone.',
        confirmLabel: 'Discard',
        cancelLabel: 'Keep editing',
        danger: true,
      });
      if (!yes) return void editor?.focus();
    }
    leave(open ? open.page.path : place ? backTo(place) : pagesHref(home.base));
  }
  const backTo = (node) => `/p/${node.short_id}`;

  function startOver() {
    settle();
    ({ title, body } = open ? open.page : EMPTY);
    base = open ? baseFrom(open.page) : EMPTY;
    restored = false;
  }

  function resolve(drop) {
    const next = rebase(base, settle(), theirs, drop);
    base = next.base;
    ({ title, body } = next.draft);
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
      cancel();
    }
  }
  function onTitleKey(e) {
    // A title is one line; Enter goes on to the text.
    if (e.key !== 'Enter' || e.metaKey || e.ctrlKey || e.isComposing) return;
    e.preventDefault();
    editor?.focus();
  }

  $effect(() =>
    registerCommands([
      { id: 'page-save', title: open ? 'Save page' : 'Create page', group: 'Writing', keys: 'mod+enter', bind: false, icon: 'check', run: save },
      { id: 'page-cancel', title: 'Stop without saving', group: 'Writing', keys: 'escape', bind: false, icon: 'x', run: cancel },
    ]),
  );
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Cmd+Enter and Esc work in the whole form) -->
<form class="editing" aria-label={open ? 'Edit page' : 'New page'} onsubmit={(e) => (e.preventDefault(), save())} onkeydown={onKey}>
  <div class="bar">
    <h1 class="what" tabindex="-1">{open ? 'Editing' : 'New page'}</h1>
    {#if !open && (parent || after)}
      <p class="place">
        {#if place}in {place.title}{:else}at the top level{/if}
        {#if place && parent}<Button size="sm" variant="ghost" onclick={() => (atTop = true)}>Put it at the top level</Button>{/if}
      </p>
    {/if}
    <span class="gap"></span>
    {#if writesPaused()}<PausedNote />{:else}<span class="keys"><Kbd keys="mod+enter" subtle /> to {open ? 'save' : 'create'}</span>{/if}
    <Button variant="ghost" onclick={cancel}>Cancel</Button>
    <Button type="submit" variant="primary" loading={saving} disabled={writesPaused()}>{open ? 'Save' : 'Create'}</Button>
  </div>

  {#if both.length}
    <div class="conflict-note"><ConflictNote {by} bind:open={showTheirs} onkeep={() => resolve([])} ontake={() => resolve(both)}>
      {#if both.includes('title')}<p class="their-title">{theirs.title}</p>{/if}
      {#if both.includes('body')}<PageText source={theirs.body} project={home.project} links={false} />{/if}
    </ConflictNote></div>
  {:else if restored}
    <p class="restored" role="status"><Icon name="refresh" size={14} />Restored your unsaved draft. <Button size="sm" variant="ghost" onclick={startOver}>Discard it</Button></p>
  {/if}

  <textarea
    class="title"
    rows="1"
    maxlength="255"
    placeholder="Title"
    aria-label="Title"
    aria-invalid={titleError ? 'true' : undefined}
    aria-describedby={titleError ? 'page-title-error' : undefined}
    bind:this={titleField}
    bind:value={() => title, (v) => ((title = v.replace(/[\r\n]+/g, ' ')), (titleError = ''))}
    onkeydown={onTitleKey}
  ></textarea>
  {#if titleError}<p class="error" id="page-title-error" role="alert">{titleError}</p>{/if}

  <div class="page-text writing">
    <RichEditor bind:this={editor} bind:value={body} label="Text of the page" placeholder="Write something…" project={home.project} minRows={14} hideActions {saving} onsave={save} oncancel={cancel} />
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
    margin: calc(-1 * var(--space-3)) 0 var(--space-5);
    padding: var(--space-3) 0;
    background: var(--bg);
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
    margin: 0 0 var(--space-5);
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
    margin: calc(-1 * var(--space-3)) 0 var(--space-4);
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
    top: calc(var(--topbar-height) + 58px);
    z-index: 2;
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
    .writing {
      margin-inline: 0;
    }
    .writing :global(:is(.ProseMirror, .pad, .placeholder, .as-rich textarea)) {
      padding: var(--space-4);
    }
  }
</style>
