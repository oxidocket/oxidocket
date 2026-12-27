<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One timeline of comments and field changes, oldest first, with the
  // comment box at the end (members and admins can comment). Comments are Markdown; authors edit and delete
  // their own, project admins moderate.
  import { goBackTo } from '../../lib/a11y.js';
  import { keepInView } from '../../lib/scroll.js';
  import Avatar from '../../components/Avatar.svelte';
  import Icon from '../../components/Icon.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import Markdown from '../Markdown.svelte';
  import RichEditor from '../../editor/RichEditor.svelte';
  import { tick, untrack } from 'svelte';
  import { onArrival } from '../../state/arrival.svelte.js';
  import { ApiError, api } from '../../lib/api.js';
  import { serverNow } from '../../lib/clock.js';
  import KeptDraft from '../../components/KeptDraft.svelte';
  import KeptTexts from './KeptTexts.svelte';
  import { takeStrayKeys } from '../../lib/strayKeys.js';
  import { showsIssue } from '../../lib/issueKeys.js';
  import { askDiscard, guardUnsaved } from '../../state/leaveGuard.js';
  import { hasArrived, onItsWay, sendNew, takeAnswers } from '../../state/outbox.svelte.js';
  import { withNew } from '../../lib/lists.js';
  import { STILL_UNSAVED, clearDraft, clearSent, keptText, loadDraft, loadSent, noteSent, restAfter, saveDraft } from '../../lib/drafts.js';
  import { writesPaused } from '../../state/instance.svelte.js';
  import { describeChange } from '../../lib/activityText.js';
  import { formatDateTime, relativeTime } from '../../lib/format.js';
  import { issuePaths } from '../../lib/prefetch.js';
  import { errorText, fetchSection, failToast } from '../../state/issues.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { saved, toast } from '../../state/toasts.svelte.js';

  /** `why`: what keeps you from writing here, if you may not; `level`: of the heading.
   * @type {{ issue: any, meta: any, level?: number, rev?: number, why?: string }} */
  let { issue, meta, level = 3, rev = 0, why = '' } = $props();

  let items = $state.raw(null);
  /** Whether `items` are what the server has, not just what we could get. */
  let known = $state(false);
  let show = $state('all');
  const key = $derived(issue.key);
  // Unsaved comments survive reloads and lost sessions (lib/drafts.js).
  let draft = $state('');
  /** The issue `draft` belongs to: switching issues (j/k) loads its own draft. */
  let draftFor = $state(null);
  /** What was in the box from an earlier visit. */
  let found = '';
  $effect(() => {
    const k = key;
    untrack(() => {
      // The last words belong to the issue before.
      composer?.flush();
      commentEditor?.flush();
      editing = items = null;
      known = false;
      draft = found = loadDraft(k, 'comment') ?? '';
      draftFor = k;
      // Also if both have the same, such as nothing.
      composer?.begin();
    });
  });
  /** The comment on its way: from here, or from an earlier visit. */
  const outgoing = (issueKey) => `comment ${issueKey}`;
  const sending = $derived(onItsWay(outgoing(key)));
  let editing = $state(null);
  /** The draft of the comment being edited. Not `editing`: an editor that is
   * closed hands over its last words after that has changed. */
  let editDraft = null;
  let editText = $state('');
  /** The text its comment has. */
  let editBase = '';
  /** What is on its way to a comment, by its ID. */
  let sent = $state.raw({});
  // Answers may come when nobody looks at this any more, or at another issue.
  let left = false;
  $effect(() => () => (left = true));
  const showing = (issueKey) => !left && key === issueKey;
  const on = (issueKey) => (showing(issueKey) ? '' : ` on ${issueKey}`);
  /** @type {RichEditor} */ let composer = $state();
  /** @type {RichEditor} */ let commentEditor = $state();

  const base = $derived(`/issues/${encodeURIComponent(key)}`);
  const matching = $derived((items ?? []).filter((a) => show === 'all' || (show === 'comments' ? a.kind === 'comment' : a.kind !== 'comment')));
  // Long histories render the latest entries; older ones on request.
  const PAGE = 50;
  let limit = $state(PAGE);
  $effect(() => {
    key;
    show;
    limit = PAGE;
  });
  const hidden = $derived(Math.max(0, matching.length - limit));
  const visible = $derived(hidden ? matching.slice(hidden) : matching);
  const commentCount = $derived((items ?? []).filter((a) => a.kind === 'comment').length);
  const canModerate = (a) => !writesPaused() && (a.actor?.id === session.user?.id || meta.isAdmin);

  // A link to `#comment-<id>` (e.g. from a notification) scrolls to that
  // comment and highlights it, showing earlier entries if it is among them.
  let flashed = $state(null);
  let flashing;
  onArrival((hash, returning) => {
    const id = /^#comment-([0-9a-f-]{36})$/i.exec(hash)?.[1];
    if (!id) return;
    const isIt = (a) => a.kind === 'comment' && a.id === id;
    if (!items?.some(isIt)) return false;
    const idx = matching.findIndex(isIt);
    if (idx < 0) {
      if (returning) return;
      show = 'all';
      return false;
    }
    // With some before it: new ones at the end must not push it out.
    if (idx < matching.length - limit) limit = matching.length - idx + PAGE;
    if (returning) return;
    let stop = () => {};
    let gone = false;
    clearTimeout(flashing);
    flashed = null;
    tick().then(() => {
      const el = document.getElementById(`comment-${id}`);
      if (gone || !el) return;
      // Content still loading above it would push it down: keep it in view
      // until the page settles (or the reader scrolls).
      stop = keepInView(el, { smooth: !matchMedia('(prefers-reduced-motion: reduce)').matches });
      el.focus({ preventScroll: true });
      flashed = id;
      flashing = setTimeout(() => (flashed = null), 2500);
    });
    return () => ((gone = true), stop());
  });
  /** All of it. `get` asks for the first page, which may be prefetched with the issue. */
  async function activityOf(issueKey, get = fetchSection) {
    const first = issuePaths(issueKey).activity;
    let page = await get(first);
    const list = [...page.items];
    while (page.next_cursor) {
      page = await api.get(`${first}&cursor=${encodeURIComponent(page.next_cursor)}`);
      list.push(...page.items);
    }
    return list;
  }
  let loadSeq = 0;
  let loading = false;
  async function load() {
    let list;
    const mine = ++loadSeq;
    loading = true;
    try {
      list = await activityOf(key);
      if (mine !== loadSeq) return;
      // Someone deleted the comment that is being edited.
      if (editing && !list.some((a) => a.id === editing)) {
        if (document.activeElement?.closest('.comment .editor')) takeStrayKeys();
        editing = null;
      }
      items = list;
      known = true;
      // What is written here was saved, from an earlier visit.
      if (editing && !(editing in sent) && list.find((a) => a.id === editing)?.body === editText) {
        editBase = editText;
        keepEdit(editText);
      }
    } catch {
      if (mine === loadSeq) items ??= [];
    } finally {
      if (mine === loadSeq) loading = false;
    }
    if (list && mine === loadSeq) noticeSent(list);
  }
  /** Show a change that the server has. A list asked for before it may lack it. */
  function change(next) {
    items = next(items ?? []);
    if (loading) load();
  }
  // Once per change: `rev` bumps on live events; `key` changes with j/k.
  $effect(() => {
    rev;
    key;
    load();
  });

  const keepDraft = (text) => draftFor && saveDraft(draftFor, 'comment', text);
  const editField = (id) => `comment-${id}`;
  // A text that is only opened is not a draft.
  const keepEdit = (text) => editDraft && saveDraft(...editDraft, text === editBase ? '' : text);
  $effect(() => keepDraft(draft));
  $effect(() => keepEdit(editText));

  // Leaving asks, unless the text was here before or is on its way.
  $effect(() =>
    guardUnsaved('Your comment is not sent yet.', (href) => {
      if (href && showsIssue(href, key)) return false;
      composer?.flush();
      commentEditor?.flush();
      return (!!composer && !!draft.trim() && draft !== found && !(href && draft === sending)) || (!!editing && editText !== editBase);
    }),
  );
  // Who may not write here any more finds an edit below, too.
  $effect(() => {
    if (meta.project && !meta.canContribute) editing = null;
  });

  // A comment that is gone, and an edit of it is still here for its writer.
  const orphan = $derived.by(() => {
    const ids = new Set(items?.map((a) => editField(a.id)));
    return (field) => field.startsWith(editField('')) && !ids.has(field);
  });

  export function focusComposer() {

    composer?.focus();
  }

  async function post(text) {
    if (!text.trim()) return;
    const at = key;
    try {
      await sendNew(outgoing(at), text, () => sendOnce(at, text), () => saveDraft(at, 'comment', restAfter(text, loadDraft(at, 'comment') ?? '')));
    } catch (e) {
      if (loadSent(at, 'comment')) toast.error(`The server did not answer, so your comment${on(at)} may or may not be posted. If you send the same text again, we check first.`);
      else failToast(`Your comment${on(at)} wasn't posted`, e);
    }
  }
  /** Longer, and nobody knows any more (ms). */
  const PATIENCE = 30_000;
  /** Not when nothing answered, or only something in between: then it may have arrived. */
  const isAnswer = (e) => e instanceof ApiError && (e.blocked || ![0, 502, 504].includes(e.status));
  /** The comment that `sent` became, if it is in the list. */
  const madeFrom = (sent, list) => {
    const a = list.find((x) => x.kind === 'comment' && x.actor?.id === session.user?.id && x.body.trim() === sent.text.trim() && Date.parse(x.at) >= sent.since);
    return a && { id: a.id, created_at: a.at, author: a.actor, body: a.body };
  };
  /** The list can have a comment before its answer comes, or without one. */
  function noticeSent(list) {
    const sent = loadSent(key, 'comment');
    const made = sent && madeFrom(sent, list);
    if (!made) return;
    clearSent(key, 'comment');
    if (hasArrived(outgoing(key), made)) return;
    posted(made, sent.text);
    toast.success('Your comment was posted');
  }
  /** Post a comment, unless it turns out that it arrived the last time. */
  async function sendOnce(at, text) {
    const path = `/issues/${encodeURIComponent(at)}/comments`;
    const sentBefore = loadSent(at, 'comment');
    const before = sentBefore?.text === text ? sentBefore : null;
    if (before) {
      const list = await activityOf(at, (first) => api.get(first, { signal: AbortSignal.timeout(PATIENCE) }));
      const made = madeFrom(before, list);
      if (made) {
        clearSent(at, 'comment');
        return made;
      }
    }
    // The clock of the server, give or take a little.
    const note = before ?? { text, since: serverNow() - 5000 };
    noteSent(at, 'comment', note);
    // Another comment may be on its way by the time this one is answered.
    const settled = () => loadSent(at, 'comment')?.since === note.since && clearSent(at, 'comment');
    try {
      const made = await api.post(path, { body: text }, { signal: AbortSignal.timeout(PATIENCE) });
      settled();
      return made;
    } catch (e) {
      if (isAnswer(e)) settled();
      throw e;
    }
  }
  function posted(c, text) {
    composer?.flush();
    const writing = !!document.activeElement?.closest('.composer');
    const rest = restAfter(text, draft);
    if (composer) composer.goOn(rest);
    else draft = rest;
    // The button that was pressed is no place to write on.
    if (draft && writing) tick().then(() => document.activeElement?.closest('.composer .text') || composer?.focus());
    // The live update may have brought it already.
    change((list) => withNew(list, { kind: 'comment', id: c.id, at: c.created_at, actor: c.author, body: c.body }));
  }
  $effect(() => takeAnswers(outgoing(key), posted));

  function startEdit(a) {
    // The last words of another edit belong to that one.
    commentEditor?.flush();
    editBase = a.body;
    editText = loadDraft(key, editField(a.id)) ?? a.body;
    editDraft = [key, editField(a.id)];
    editing = a.id;
  }

  function stopEdit() {
    clearDraft(...editDraft);
    const id = editing;
    editing = editDraft = null;
    goBackTo(() => document.querySelector(`#comment-${CSS.escape(id)} [aria-label="Edit comment"]`));
  }

  async function cancelEdit() {
    const id = editing;
    const files = commentEditor?.missing() ?? [];
    if ((editText !== editBase || files.length) && !(await askDiscard({ sent: id in sent, files }))) return commentEditor?.focus();
    if (editing === id) stopEdit();
  }

  async function saveEdit(a, text) {
    const { id } = a;
    if (!text.trim() || id in sent) return;
    const at = key;
    const open = () => showing(at) && editing === id;
    sent = { ...sent, [id]: text };
    try {
      await api.patch(`${base}/comments/${id}`, { body: text });
      if (showing(at)) change((list) => list.map((x) => (x.id === id ? { ...x, body: text, edited_at: new Date().toISOString() } : x)));
      if (!open()) {
        // What is kept may be newer.
        if (loadDraft(at, editField(id)) === text) clearDraft(at, editField(id));
        return;
      }
      commentEditor?.flush();
      if (editText === text && !commentEditor?.isWaiting()) return stopEdit();
      editBase = text;
      keepEdit(editText);
      saved('Comment', { detail: STILL_UNSAVED });
    } catch (e) {
      // The text stays where it is: in the editor, or as a draft.
      failToast(`Your edit${on(at)} wasn't saved`, e);
      if (e?.status === 404 && showing(at)) load();
    } finally {
      const { [id]: _, ...rest } = sent;
      sent = rest;
    }
  }

  async function remove(a) {
    const at = key;
    const without = (list) => list.filter((x) => x.id !== a.id);
    items = without(items);
    try {
      await api.delete(`${base}/comments/${a.id}`);
      if (showing(at)) change(without);
      toast.info('Comment deleted');
    } catch (e) {
      if (showing(at)) change((list) => withNew(list, a).toSorted((x, y) => new Date(x.at) - new Date(y.at)));
      failToast(`The comment${on(at)} wasn't deleted`, e);
    }
  }

  const name = (u) => u?.display_name || u?.username || 'Someone';
  /** Collapse the header of consecutive changes by the same person. */
  const continues = (list, i) => i > 0 && list[i - 1].kind !== 'comment' && list[i].kind !== 'comment' && list[i - 1].actor?.id === list[i].actor?.id && new Date(list[i].at) - new Date(list[i - 1].at) < 120000;
</script>

<section class="timeline" aria-labelledby="tl-h">
  <header>
    <svelte:element this={`h${level}`} id="tl-h" class="heading">Activity</svelte:element>
    <div class="filter" role="group" aria-label="Show">
      <button type="button" aria-pressed={show === 'all'} onclick={() => (show = 'all')}>All</button>
      <button type="button" aria-pressed={show === 'comments'} onclick={() => (show = 'comments')}>Comments{#if commentCount}<span class="n">{commentCount}</span>{/if}</button>
      <button type="button" aria-pressed={show === 'history'} onclick={() => (show = 'history')}>History</button>
    </div>
  </header>

  {#if items === null}
    <Skeleton lines={3} />
  {:else}
    {#if hidden}
      <button type="button" class="earlier" onclick={() => (limit += 100)}>
        Show {Math.min(hidden, 100)} earlier {hidden === 1 ? 'entry' : 'entries'}{hidden > 100 ? ` (of ${hidden})` : ''}
      </button>
    {/if}
    <ol>
      {#each visible as a, i (a.kind + a.id)}
        {#if a.kind === 'comment'}
          <li class="comment" class:flash={flashed === a.id} id="comment-{a.id}" tabindex="-1">
            <Avatar user={a.actor} size={28} />
            <div class="card">
              <div class="meta">
                <strong>{name(a.actor)}</strong>
                <time datetime={a.at} title={formatDateTime(a.at)}>{relativeTime(a.at)}</time>
                {#if a.edited_at && a.edited_at !== a.at}<span class="edited" title="Edited {formatDateTime(a.edited_at)}">edited</span>{/if}
                {#if canModerate(a) && editing !== a.id}
                  <span class="actions">
                    <IconButton icon="pencil" size="sm" label="Edit comment" onclick={() => startEdit(a)} />
                    <IconButton icon="trash" size="sm" label="Delete comment" onclick={() => remove(a)} />
                  </span>
                {/if}
              </div>
              {#if editing === a.id}
                <RichEditor bind:this={commentEditor} project={issue.project_key} bind:value={editText} ondraft={keepEdit} label="Edit comment" autofocus saving={a.id in sent} saveLabel="Save" onsave={(t) => saveEdit(a, t)} oncancel={cancelEdit} minRows={3} />
              {:else}
                <Markdown project={issue.project_key} source={a.body} compact />
                {#if canModerate(a) && meta.canContribute && !(a.id in sent)}
                  <KeptDraft draft={key} load={(key) => keptText(key, editField(a.id))} clear={(key) => clearDraft(key, editField(a.id))} what="Your change to a comment" of="this comment" oncontinue={() => startEdit(a)} />
                {/if}
              {/if}
            </div>
          </li>
        {:else}
          {@const c = a.kind === 'created' ? { text: 'created the issue' } : describeChange(a)}
          <li class="change" class:cont={continues(visible, i)}>
            <span class="dot" aria-hidden="true"><Icon name={a.kind === 'created' ? 'plus' : 'activity'} size={12} /></span>
            <p>
              <strong>{name(a.actor)}</strong>
              {c.text}{#if c.from !== undefined || c.to !== undefined}:
                {#if c.from}<span class="val old">{c.from}</span>{/if}{#if c.from && c.to}<Icon name="arrow-right" size={12} class="arrow" />{/if}{#if c.to}<span class="val">{c.to}</span>{/if}
              {/if}
              <time datetime={a.at} title={formatDateTime(a.at)}>{relativeTime(a.at)}</time>
            </p>
          </li>
        {/if}
      {:else}
        <li class="none">{show === 'comments' ? 'No comments yet.' : 'Nothing here yet.'}</li>
      {/each}
    </ol>
  {/if}

  {#if known && meta.canContribute}<KeptTexts issueKey={key} why="The comment was deleted." only={orphan} />{/if}

  <!-- Kept during maintenance (Save is disabled there), so drafts stay in view. -->
  {#if meta.canContribute}
    <div class="composer">
      <Avatar user={session.user} size={28} />
      <div class="grow">
        <RichEditor bind:this={composer} project={issue.project_key} bind:value={draft} ondraft={keepDraft} label="Add a comment" placeholder="Add a comment…" saveLabel="Comment" saving={sending !== null} onsave={post} minRows={2} />
      </div>
    </div>
  {:else if meta.project}
    <KeptTexts issueKey={key} {why} only={(field) => field !== 'description'} />
  {/if}
</section>

<style>
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .heading {
    font-size: var(--text-md);
  }
  .filter {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    border: 1px solid var(--border);
  }
  .filter button {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    height: 24px;
    padding: 0 var(--space-2);
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .filter button[aria-pressed='true'] {
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-1);
  }
  .n {
    font-variant-numeric: tabular-nums;
    color: var(--text-muted);
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    position: relative;
  }
  /* The thread line ties changes together. */
  ol::before {
    content: '';
    position: absolute;
    left: 13px;
    top: 8px;
    bottom: 8px;
    width: 1px;
    background: var(--border);
  }
  li {
    position: relative;
  }
  .change {
    display: flex;
    gap: var(--space-3);
    padding: var(--space-1-5) 0;
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .change.cont {
    padding-top: 0;
  }
  .change.cont strong {
    visibility: hidden;
    width: 0;
    display: inline-block;
    overflow: hidden;
  }
  .dot {
    flex: none;
    display: grid;
    place-items: center;
    width: 27px;
    height: 20px;
    color: var(--text-faint);
  }
  .dot :global(svg) {
    background: var(--bg);
    border-radius: 50%;
    padding: 1px;
    box-sizing: content-box;
  }
  .change p {
    min-width: 0;
    line-height: 20px;
  }
  .change strong,
  .meta strong {
    color: var(--text);
    font-weight: var(--weight-semibold);
  }
  .val {
    display: inline-block;
    max-width: 28ch;
    padding: 0 var(--space-1-5);
    border-radius: var(--radius-xs);
    background: var(--surface-3);
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    vertical-align: bottom;
  }
  .val.old {
    color: var(--text-muted);
  }
  .change :global(.arrow) {
    display: inline-block;
    margin: 0 var(--space-1);
    vertical-align: -1px;
  }
  time {
    margin-left: var(--space-1-5);
    color: var(--text-faint);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  .comment {
    display: flex;
    gap: var(--space-3);
    padding: var(--space-2) 0;
    border-radius: var(--radius-md);
    transition: background-color var(--dur-3, 400ms) var(--ease-out);
  }
  .comment:focus {
    outline: none;
  }
  .comment.flash {
    background: var(--accent-soft);
    box-shadow: 0 0 0 6px var(--accent-soft);
  }
  .card {
    flex: 1;
    min-width: 0;
    padding: var(--space-2-5) var(--space-3) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  .card > :global(.kept) {
    margin: var(--space-3) 0 0;
  }
  .meta {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    margin-bottom: var(--space-1);
    font-size: var(--text-sm);
  }
  .meta time {
    margin-left: var(--space-1);
  }
  .edited {
    font-size: var(--text-xs);
    color: var(--text-faint);
  }
  .actions {
    margin-left: auto;
    display: inline-flex;
    opacity: 0;
    transition: opacity var(--dur-1);
  }
  .comment:hover .actions,
  .comment:focus-within .actions {
    opacity: 1;
  }
  @media (hover: none) {
    .actions {
      opacity: 1;
    }
  }
  .none {
    padding: var(--space-3) 0 var(--space-3) 40px;
    color: var(--text-faint);
    font-size: var(--text-sm);
  }
  .earlier {
    display: block;
    margin: 0 0 var(--space-2) 40px;
    padding: var(--space-1) var(--space-2);
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .earlier:hover {
    color: var(--text);
    border-color: var(--control-border);
  }
  .composer {
    display: flex;
    gap: var(--space-3);
    margin-top: var(--space-3);
    position: relative;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
</style>
