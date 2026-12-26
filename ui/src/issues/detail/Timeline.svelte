<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One timeline of comments and field changes, oldest first, with the
  // comment box at the end (members and admins can comment). Comments are Markdown; authors edit and delete
  // their own, project admins moderate.
  import { keepInView } from '../../lib/scroll.js';
  import Avatar from '../../components/Avatar.svelte';
  import Icon from '../../components/Icon.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import Markdown from '../Markdown.svelte';
  import RichEditor from '../../editor/RichEditor.svelte';
  import { tick, untrack } from 'svelte';
  import { nav } from '../../state/nav.svelte.js';
  import { api } from '../../lib/api.js';
  import KeptTexts from './KeptTexts.svelte';
  import { showsIssue } from '../../lib/issueKeys.js';
  import { guardUnsaved } from '../../state/leaveGuard.js';
  import { clearDraft, loadDraft, restAfter, saveDraft } from '../../lib/drafts.js';
  import { writesPaused } from '../../state/instance.svelte.js';
  import { describeChange } from '../../lib/activityText.js';
  import { formatDateTime, relativeTime } from '../../lib/format.js';
  import { issuePaths } from '../../lib/prefetch.js';
  import { errorText, fetchSection, failToast } from '../../state/issues.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** `why`: what keeps you from writing here, if you may not.
   * @type {{ issue: any, meta: any, rev?: number, why?: string }} */
  let { issue, meta, rev = 0, why = '' } = $props();

  let items = $state.raw(null);
  let show = $state('all');
  const key = $derived(issue.key);
  // Unsaved comments survive reloads and lost sessions (lib/drafts.js).
  let draft = $state('');
  /** The issue `draft` belongs to: switching issues (j/k) loads its own draft. */
  let draftFor = $state(null);
  /** What was in the box from an earlier visit, and what is being sent. */
  let found = '';
  let sending = null;
  $effect(() => {
    const k = key;
    untrack(() => {
      // The last words belong to the issue before.
      composer?.flush();
      commentEditor?.flush();
      editing = null;
      draft = found = loadDraft(k, 'comment') ?? '';
      draftFor = k;
    });
  });
  let posting = $state(false);
  let editing = $state(null);
  /** The issue of the comment being edited, for its draft. */
  let editFor = '';
  let editText = $state('');
  let saving = $state(false);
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
let jumpedTo = null;
$effect(() => {
  const id = /#comment-([0-9a-f-]{36})$/i.exec(nav.href ?? '')?.[1];
  if (!id || !items || id === jumpedTo) return;
  untrack(() => {
    const idx = matching.findIndex((a) => a.kind === 'comment' && a.id === id);
    if (idx < 0) return;
    jumpedTo = id;
    if (idx < matching.length - limit) limit = matching.length - idx;
    tick().then(() => {
      const el = document.getElementById(`comment-${id}`);
      // Content still loading above it would push it down: keep it in view
      // until the page settles (or the reader scrolls).
      if (el) keepInView(el, { smooth: !matchMedia('(prefers-reduced-motion: reduce)').matches });
      el?.focus({ preventScroll: true });
      flashed = id;
      setTimeout(() => (flashed = null), 2500);
    });
  });
});
  let loadSeq = 0;
  async function load() {
    const mine = ++loadSeq;
    try {
      // First page possibly prefetched with the issue; then any further pages.
      const first = issuePaths(key).activity;
      let page = await fetchSection(first);
      const list = [...page.items];
      while (page.next_cursor) {
        page = await api.get(`${first}&cursor=${encodeURIComponent(page.next_cursor)}`);
        list.push(...page.items);
      }
      if (mine === loadSeq) items = list;
    } catch {
      items ??= [];
    }
  }
  // Once per change: `rev` bumps on live events; `key` changes with j/k.
  $effect(() => {
    rev;
    key;
    load();
  });

  const keepDraft = (text) => draftFor && saveDraft(draftFor, 'comment', text);
  const keepEdit = (text) => editing && saveDraft(editFor, `comment-${editing}`, text);
  $effect(() => keepDraft(draft));
  $effect(() => keepEdit(editText));

  // Leaving asks, unless the text was here before or is on its way.
  $effect(() =>
    guardUnsaved('Your comment is not sent yet.', (href) => {
      if (href && showsIssue(href, key)) return false;
      composer?.flush();
      commentEditor?.flush();
      return (!!composer && !!draft.trim() && draft !== found && !(href && draft === sending)) || (!!editing && editText !== items?.find((a) => a.id === editing)?.body);
    }),
  );
  // Who may not write here any more finds an edit below, too.
  $effect(() => {
    if (meta.project && !meta.canContribute) editing = null;
  });

  export function focusComposer() {
    composer?.focus();
  }

  async function post(text) {
    if (!text.trim() || posting) return;
    posting = true;
    const at = key;
    sending = text;
    try {
      const c = await api.post(`${base}/comments`, { body: text });
      if (key !== at) return saveDraft(at, 'comment', restAfter(text, loadDraft(at, 'comment') ?? ''));
      composer?.flush();
      const writing = !!document.activeElement?.closest('.composer');
      draft = restAfter(text, draft);
      // Another text takes the caret away.
      if (draft && writing) tick().then(() => composer?.focus());
      saveDraft(at, 'comment', draft);
      items = [...(items ?? []), { kind: 'comment', id: c.id, at: c.created_at, actor: c.author, body: c.body }];
    } catch (e) {
      failToast(`Your comment wasn't posted`, e);
    } finally {
      posting = false;
      sending = null;
    }
  }

  function startEdit(a) {
    // The last words of another edit belong to that one.
    commentEditor?.flush();
    editText = loadDraft(key, `comment-${a.id}`) ?? a.body;
    editFor = key;
    editing = a.id;
  }

  function stopEdit(id) {
    clearDraft(key, `comment-${id}`);
    editing = null;
  }

  async function saveEdit(a, text) {
    if (!text.trim()) return;
    saving = true;
    const before = items;
    const at = key;
    items = items.map((x) => (x.id === a.id ? { ...x, body: text, edited_at: new Date().toISOString() } : x));
    stopEdit(a.id);
    try {
      await api.patch(`${base}/comments/${a.id}`, { body: text });
    } catch (e) {
      failToast(`Your edit wasn't saved`, e);
      // On another issue by now: it waits as a draft.
      if (key !== at) return saveDraft(at, `comment-${a.id}`, text);
      items = before;
      // What is being written in another comment belongs to that one.
      commentEditor?.flush();
      editFor = at;
      editing = a.id;
      editText = text;
    } finally {
      saving = false;
    }
  }

  async function remove(a) {
    const before = items;
    items = items.filter((x) => x.id !== a.id);
    try {
      await api.delete(`${base}/comments/${a.id}`);
      toast.info('Comment deleted');
    } catch (e) {
      items = before;
      failToast(`The comment wasn't deleted`, e);
    }
  }

  const name = (u) => u?.display_name || u?.username || 'Someone';
  /** Collapse the header of consecutive changes by the same person. */
  const continues = (list, i) => i > 0 && list[i - 1].kind !== 'comment' && list[i].kind !== 'comment' && list[i - 1].actor?.id === list[i].actor?.id && new Date(list[i].at) - new Date(list[i - 1].at) < 120000;
</script>

<section class="timeline" aria-labelledby="tl-h">
  <header>
    <h3 id="tl-h">Activity</h3>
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
                <RichEditor bind:this={commentEditor} project={issue.project_key} bind:value={editText} ondraft={keepEdit} label="Edit comment" autofocus saving={saving} saveLabel="Save" onsave={(t) => saveEdit(a, t)} oncancel={() => stopEdit(a.id)} minRows={3} />
              {:else}
                <Markdown project={issue.project_key} source={a.body} compact />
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

  <!-- Kept during maintenance (Save is disabled there), so drafts stay in view. -->
  {#if meta.canContribute}
    <div class="composer">
      <Avatar user={session.user} size={28} />
      <div class="grow">
        <RichEditor bind:this={composer} project={issue.project_key} bind:value={draft} ondraft={keepDraft} label="Add a comment" placeholder="Add a comment…" saveLabel="Comment" saving={posting} onsave={post} minRows={2} />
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
  h3 {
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
