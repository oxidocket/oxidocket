<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One issue, everything about it, editable in place. Used as the side
  // panel over the project list and as the full page at /issues/KEY-123
  // (boards can embed it too). Stays live over SSE: changes by others flash
  // the fields they touched and are announced to screen readers.
  import Button from '../../components/Button.svelte';
  import ConflictNote from '../../components/ConflictNote.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import TicketsOff from '../../routes/projects/TicketsOff.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Menu from '../../components/Menu.svelte';
  import Icon from '../../components/Icon.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import ProjectSwatch from '../../components/ProjectSwatch.svelte';
  import TypeIcon from '../TypeIcon.svelte';
  import Markdown from '../Markdown.svelte';
  import KeptDraft from '../../components/KeptDraft.svelte';
  import KeptTexts from './KeptTexts.svelte';
  import RichEditor from '../../editor/RichEditor.svelte';
  import Fields from './Fields.svelte';
  import PausedNote from '../../components/PausedNote.svelte';
  import { writesPaused } from '../../state/instance.svelte.js';
  import SubIssues from './SubIssues.svelte';
  import Links from './Links.svelte';
  import { goBackTo } from '../../lib/a11y.js';
  import Timeline from './Timeline.svelte';
  import { flushSync, tick, untrack } from 'svelte';
  import { api } from '../../lib/api.js';
  import { createAnnouncer } from '../../lib/announce.js';
  import { STILL_UNSAVED, clearBasedDraft, clearDraft, draftFields, keptText, loadBasedDraft, loadDraft, saveBasedDraft, saveDraft } from '../../lib/drafts.js';
  import { copyText } from '../../lib/clipboard.js';
  import { fieldsPhrase } from '../../lib/activityText.js';
  import { ISSUE_KEYS, showsIssue } from '../../lib/issueKeys.js';
  import { editIssue, errorText, failToast, issueStore, prefetchSections } from '../../state/issues.svelte.js';
  import { projectMeta } from '../../state/projectMeta.svelte.js';
  import { issueUi } from '../../state/issueUi.svelte.js';
  import { live } from '../../state/live.svelte.js';
  import { nav, navigate, page } from '../../state/nav.svelte.js';
  import { refsHeard } from '../../state/references.svelte.js';
  import { registerCommands } from '../../state/registry.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { saved, toast } from '../../state/toasts.svelte.js';
  import { recordView } from '../../search/recent.js';
  import MentionedIn from '../../links/MentionedIn.svelte';
  import { takeStrayKeys } from '../../lib/strayKeys.js';
  import { typedText } from '../../lib/typeahead.js';
  import { askDiscard, guardUnsaved } from '../../state/leaveGuard.js';

  /** @type {{ issueKey: string, mode?: 'page'|'panel', onclose?: () => void, onready?: () => void, headingId?: string }} */
  let { issueKey, mode = 'page', onclose, onready, headingId = 'issue-title' } = $props();

  let issue = $state.raw(null);
  /** @type {'loading'|'ready'|'missing'|'deleted'|'noaccess'|'error'} */
  let status = $state('loading');
  let error = $state('');
  /** Who deleted it, when we know. */
  let deletedBy = $state('');
  // One counter per section, so a change refetches only the sections it affects.
  let activityRev = $state(0);
  let linksRev = $state(0);
  let watchersRev = $state(0);
  let subsRev = $state(0);
  let flashed = $state(new Set());
  let announce = $state('');
  let editingSummary = $state(false);
  let summaryDraft = $state('');
  let editingDesc = $state(false);
  /** @type {HTMLElement} */ let root = $state();
  let descDraft = $state('');
  /** The issue whose description is on its way. */
  let savingDesc = $state('');
  /** The issue `descDraft` is written for: its last words may come when another is shown. */
  let descFor = '';
  /** The version the description edit started from (for the stale-edit check). */
  let descBase = $state('');
  /** The description text the edit started from. */
  let descBaseText = $state('');
  let descRestored = $state(false);
  /** Someone else changed the description while you were editing it. */
  let conflict = $state(null);
  let showTheirs = $state(false);
  let confirmDelete = $state(false);
  let deleting = $state(false);
  /** @type {any} */ let fields = $state();
  /** @type {any} */ let timeline = $state();
  /** Answers may come when nobody looks at this any more. */
  let left = false;
  $effect(() => () => (left = true));
  /** Counts what makes us ask for the issue once more. */
  let again = $state(0);

  const projectKey = $derived(issueKey.split('-')[0].toUpperCase());
  const meta = $derived(projectMeta(projectKey));
  const canEdit = $derived(meta.canEdit);
  const canDelete = $derived(canEdit && (meta.isAdmin || issue?.reporter?.id === session.user?.id));
  // Primitives, so effects re-run only when these change, not on every edit.
  const issueId = $derived(issue?.id ?? null);
  const liveKey = $derived(issue?.key ?? null);
  /** A copy from a list came without the description: it is unknown then, not empty. */
  const descUnknown = $derived(!!issue && issue.description === undefined);
  const projectId = $derived(meta.project?.id ?? null);
  const announcer = createAnnouncer({ set: (t) => (announce = t) });

  // Load (and reload when the key changes, e.g. j/k in the panel).
  $effect(() => {
    void again;
    const key = issueKey;
    const cached = untrack(() => issueStore.get(key));
    issue = cached ?? null;
    status = cached ? 'ready' : 'loading';
    editingSummary = editingDesc = false;
    conflict = null;
    const loading = issueStore.refresh(key);
    untrack(() => meta.load());
    // The sections load alongside the issue, not after it (queued after it).
    if (!cached && untrack(() => meta.ticketsOn)) prefetchSections(key);
    loading
      .then((i) => {
        if (key !== issueKey) return;
        issue = i;
        status = 'ready';
        onready?.();
        recordView({ issue: i.key });
      })
      .catch((e) => {
        if (key !== issueKey) return;
        status = notFoundStatus(e, 'missing');
        error = e?.message ?? '';
      });
  });

  $effect(() => meta.follow());
  // Tickets were switched off, or on again; or your access came back.
  $effect(() => {
    if (meta.status !== 'ready') return;
    const off = !meta.ticketsOn;
    untrack(() => {
      if (off && status !== 'off') gone('off');
      else if (!off && ['off', 'noaccess'].includes(status)) again++;
    });
  });
  $effect(() => () => announcer.dispose());

  // Edits made anywhere (list, other tabs via SSE) show here.
  $effect(() =>
    issueStore.subscribe((id, view) => {
      if (id !== untrack(() => issueId) || !view) return;
      issue = view;
      if (!issueStore.isPending(id)) untrack(arrivedDesc);
    }),
  );

  $effect(() => {
    // Beside a page, the project (or space) of the page stays the one in view.
    if (nav.route?.name !== 'page') issueUi.contextProject = projectKey;
  });

  // Usually the event of the change brings the whole issue. If none comes, ask.
  $effect(() => {
    if (!descUnknown || status !== 'ready') return;
    const timer = setTimeout(() => issueStore.full(issueKey).catch(() => {}), 1000);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    if (mode === 'page' && liveKey) page.title = `${liveKey} ${issue?.summary ?? ''}`;
    if (mode === 'page' && meta.project) page.project = meta.project.name;
    if (mode === 'page') page.missing = ['missing', 'noaccess', 'deleted'].includes(status);
  });

  function bump(...names) {
    if (names.includes('activity')) activityRev++;
    if (names.includes('links')) linksRev++;
    if (names.includes('watchers')) watchersRev++;
    if (names.includes('subs')) subsRev++;
  }

  function flash(fieldNames) {
    flashed = new Set([...flashed, ...fieldNames]);
    setTimeout(() => (flashed = new Set([...flashed].filter((f) => !fieldNames.includes(f)))), 2400);
  }

  const who = (id) => {
    const u = meta.user(id);
    return u ? u.display_name || u.username : 'Someone';
  };

  /** The issue is gone: show that, and stop following it. */
  function gone(why, actorId = null) {
    if (typing()) takeStrayKeys();
    status = why;
    deletedBy = actorId && actorId !== session.user?.id ? who(actorId) : actorId ? 'You' : '';
    if (issue) issueStore.remove(issue.id);
    issue = null;
    editingDesc = false;
  }
  /** Whether the caret is in one of the editors. */
  const typing = () => !!root?.contains(document.activeElement) && !!document.activeElement.closest('.editor');

  /** Does a project event concern this issue? */
  function about(ev, id) {
    const d = ev.data ?? {};
    if (/^(comment|link|watcher)\./.test(ev.kind)) return d.issue_id === id;
    if (ev.kind.startsWith('issue.') || ev.kind === 'board.card_moved') return (d.id ?? d.issue_id) === id;
    return false;
  }

  // Live updates. The project topic carries every change to its issues, so
  // a deletion arrives with who did it (an issue topic would just be revoked).
  $effect(() => {
    const id = issueId;
    const key = liveKey;
    const pid = projectId;
    if (!id || !pid) return;
    return live.subscribe([`project:${pid}`], (ev) => {
      refsHeard(ev);
      if (ev.kind === 'resync') {
        issueStore.refresh(key).catch(() => {});
        return bump('activity', 'links', 'watchers', 'subs');
      }
      if (ev.kind === 'revoked') return revalidate(key);
      if (!about(ev, id)) return;
      const d = ev.data ?? {};
      const other = d.actor_id && d.actor_id !== session.user?.id;
      switch (ev.kind) {
        case 'issue.updated':
        case 'board.card_moved':
          issueStore.refresh(key, { since: ev.receivedAt }).catch(() => {});
          bump('activity');
          if (d.fields?.includes('parent') || d.fields?.includes('type')) bump('subs');
          if (other) {
            flash(d.fields ?? []);
            announcer.say(`${who(d.actor_id)} changed ${fieldsPhrase(d.fields)} of ${key}`, who(d.actor_id));
            if (editingDesc && d.fields?.includes('description')) conflict = { by: who(d.actor_id) };
          }
          break;
        case 'comment.created':
        case 'comment.updated':
        case 'comment.deleted':
          bump('activity');
          if (other && ev.kind === 'comment.created') announcer.say(`${who(d.actor_id)} commented on ${key}`, who(d.actor_id));
          break;
        case 'link.created':
        case 'link.deleted':
          bump('links', 'activity');
          break;
        case 'watcher.added':
        case 'watcher.removed':
          bump('watchers');
          break;
        case 'issue.deleted':
          gone('deleted', d.actor_id);
          break;
        default:
      }
    });
  });

  /** What a failed load means: tickets switched off, `absent` (a 404), or an error. */
  const notFoundStatus = (e, absent) => (e?.problem?.type === 'tickets_disabled' ? 'off' : e?.status === 404 ? absent : 'error');

  /** The stream stopped (access changed): is the issue still there for us? */
  function revalidate(key) {
    issueStore.refresh(key).catch(async (e) => {
      if (e?.status !== 404) return;
      await meta.load({ force: true });
      gone(meta.status === 'missing' ? 'noaccess' : notFoundStatus(e, 'deleted'));
    });
  }

  // Shortcuts act on this issue (they override the list's while it's open).
  $effect(() => {
    if (status !== 'ready') return;
    const group = 'Open issue';
    // Editing keys: in the palette and the ? help only for people who may edit.
    const edit = { palette: !!canEdit, help: !!canEdit };
    const field = (id, title, keys, name) => ({ id, title, group, keys, icon: 'pencil', ...edit, run: () => canEdit && fields?.show(name) });
    return registerCommands([
      field('issue-status', 'Change status', ISSUE_KEYS.status, 'status'),
      field('issue-assign', 'Change assignee', ISSUE_KEYS.assign, 'assignee'),
      field('issue-priority', 'Change priority', ISSUE_KEYS.priority, 'priority'),
      field('issue-labels', 'Change labels', ISSUE_KEYS.labels, 'labels'),
      { id: 'issue-assign-me', title: 'Assign to me', group, keys: ISSUE_KEYS.assignMe, icon: 'user', ...edit, run: () => canEdit && fields?.assignToMe() },
      { id: 'issue-comment', title: 'Comment', group, keys: ISSUE_KEYS.comment, icon: 'message', ...edit, run: () => timeline?.focusComposer() },
      { id: 'issue-copy-link', title: `Copy link to ${untrack(() => liveKey)}`, group, icon: 'link', run: copyLink },
      { id: 'issue-edit-description', title: 'Edit description', group, keys: ISSUE_KEYS.editDescription, icon: 'pencil', ...edit, run: openDesc },
      // Asks first, like the ⋯ menu.
      ...(canDelete ? [{ id: 'issue-delete', title: `Delete ${untrack(() => liveKey)}`, group, icon: 'trash', keywords: 'delete remove issue', run: () => (confirmDelete = true) }] : []),
    ]);
  });

  async function saveSummary() {
    // Closing the field takes the focus from it, too.
    if (!editingSummary) return;
    const s = summaryDraft.trim();
    editingSummary = false;
    if (!s || s === issue.summary) return;
    editIssue(issue.key, { summary: s }, { summary: s });
  }

  function onSummaryKey(e) {
    if (e.key === 'Enter') {
      e.preventDefault();
      saveSummary();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      editingSummary = false;
    }
  }

  function startSummary() {
    if (!canEdit) return;
    summaryDraft = issue.summary;
    editingSummary = true;
  }

/** Edit the description, once it is known: what is saved replaces it. */
async function openDesc() {
  if (!canEdit || editingDesc) return;
  if (!descUnknown) return startDesc();
  const { key } = issue;
  startKeeping();
  let failure;
  await issueStore.full(key).catch((e) => (failure = e));
  // Who went on to something else is not brought back here.
  const waiting = keeping;
  stopKeeping();
  if (waiting && !failure && !left && issue?.key === key && !editingDesc) return startDesc();
  if (typedAhead) saveDraft(key, AHEAD, (loadDraft(key, AHEAD) ?? '') + typedAhead);
  const kept = typedAhead ? ' What you typed is kept for when you edit it.' : '';
  typedAhead = '';
  if (failure && !left) failToast(`The description of ${key} didn't load.${kept}`, failure);
  else if (kept) toast.info(`You left the description of ${key}.${kept}`);
}

function startDesc() {
  if (!canEdit || descUnknown) return;
  descFor = issue.key;
  const draft = loadBasedDraft(descFor, 'description');
  descRestored = !!draft;
  descBase = draft?.base.updatedAt ?? issue.updated_at;
  descBaseText = draft?.base.text ?? issue.description ?? '';
  descDraft = draft?.text ?? descBaseText;
  conflict = null;
  showTheirs = false;
  // Mount the editor now (it focuses itself), so keys typed next go into it.
  flushSync(() => (editingDesc = true));
  const typed = (loadDraft(descFor, AHEAD) ?? '') + typedAhead;
  clearDraft(descFor, AHEAD);
  typedAhead = '';
  if (typed) descEditor?.insertText(typed);
}

/**
 * Click on the description to edit it; links, buttons and selecting text work
 * as usual. A single click is only acted on after a moment, with the selection
 * checked then: a double or triple click (selecting a word or a line) cancels
 * it, and so does a drag that selected text.
 */
/** @type {RichEditor} */ let descEditor = $state();
let descClickTimer = 0;
const DESC_CLICK_MS = 250;
// Text typed during the delay, replayed into the editor once it opens.
let typedAhead = '';
/** The draft of such text, if the editor did not open. */
const AHEAD = 'description-ahead';
let keeping = false;
/** What had the focus then: who moves it means something else with the keys. */
let focusedBefore = null;
const takesText = (el) => !!el?.matches('input, textarea, select') || !!el?.isContentEditable;
function startKeeping() {
  if (keeping) return clearTimeout(descClickTimer);
  keeping = true;
  focusedBefore = document.activeElement;
  window.addEventListener('keydown', keepTyping, true);
  window.addEventListener('pointerdown', stopKeeping, true);
}
function keepTyping(e) {
  const at = document.activeElement;
  if (e.key === 'Tab' || (at !== focusedBefore && takesText(at))) return stopKeeping();
  const text = typedText(e);
  if (text == null) return;
  typedAhead += text;
  e.preventDefault();
  e.stopPropagation();
}
function stopKeeping() {
  clearTimeout(descClickTimer);
  keeping = false;
  window.removeEventListener('keydown', keepTyping, true);
  window.removeEventListener('pointerdown', stopKeeping, true);
}
function onDescClick(e) {
  stopKeeping();
  typedAhead = '';
  // A link first: it may have left the issue by now.
  if (e.detail > 1 || e.target.closest('a, button, input, textarea, summary, label') || !canEdit) return;
  startKeeping();
  descClickTimer = setTimeout(() => {
    if (window.getSelection()?.toString() || editingDesc) return stopKeeping();
    if (descUnknown) return openDesc();
    stopKeeping();
    startDesc();
  }, DESC_CLICK_MS);
}
$effect(() => () => stopKeeping());

// Keep the draft safe while typing (reloads, lost sessions, lost access),
// with its base version. Unchanged text is not a draft.
function keepDesc(text) {
  if (!descFor) return;
  if (text === descBaseText) {
    clearBasedDraft(descFor, 'description');
  } else {
    saveBasedDraft(descFor, 'description', text, { updatedAt: descBase, text: descBaseText });
  }
}
$effect(() => keepDesc(descDraft));

// Who may not write here any more finds their text below what they can read.
// Before the screen changes: then it is still known who was typing.
let could = false;
$effect.pre(() => {
  const can = meta.canContribute;
  const lost = could && !can;
  could = can;
  if (!lost) return;
  untrack(() => {
    if (typing()) takeStrayKeys();
    descEditor?.flush();
    editingDesc = false;
  });
});
/** Why nothing can be saved here. */
const why = $derived(meta.project?.is_archived ? 'The project is archived.' : !meta.canContribute ? 'You can only view this issue now.' : 'Changes are paused for maintenance.');

$effect(() =>
  guardUnsaved('Your description is not saved yet.', (href) => {
    if (href && showsIssue(href, issueKey)) return false;
    descEditor?.flush();
    return editingDesc && (descDraft !== descBaseText || descEditor?.isWaiting());
  }),
);

function stopDesc() {
  clearBasedDraft(descFor, 'description');
  descFor = '';
  editingDesc = false;
  conflict = null;
  goBackTo(() => root?.querySelector('.desc-edit, .add-desc'));
}

async function cancelDesc() {
  const at = descFor;
  const files = descEditor?.missing() ?? [];
  if ((descDraft !== descBaseText || files.length) && !(await askDiscard({ sent: savingDesc === at, files }))) return descEditor?.focus();
  if (descFor === at) stopDesc();
}

/** What is written here was saved, from an earlier visit: it is nothing unsaved any more. */
function arrivedDesc() {
  if (!editingDesc || descUnknown || savingDesc === descFor || descDraft === descBaseText || descDraft.trimEnd() !== (issue.description ?? '').trimEnd()) return;
  descBase = issue.updated_at;
  descBaseText = descDraft;
  descRestored = false;
  conflict = null;
  keepDesc(descDraft);
}

/** Send a description. Changes to other fields meanwhile are nothing to resolve. */
async function sendDesc(at, text, base) {
  const send = (updatedAt) => issueStore.update(at, { description: text, expected_updated_at: updatedAt }, { description: text });
  try {
    return await send(base.updatedAt);
  } catch (e) {
    const current = e?.status === 409 ? e.problem?.current : null;
    // Saved already, from an earlier visit.
    if (current && (current.description ?? '').trimEnd() === text.trimEnd()) return issueStore.put(current);
    if (!current || (current.description ?? '') !== base.text) throw e;
    return send(current.updated_at);
  }
}

async function saveDesc(text) {
  const at = descFor;
  const here = () => !left && descFor === at && editingDesc;
  savingDesc = at;
  try {
    const now = await sendDesc(at, text, { updatedAt: descBase, text: descBaseText });
    if (!here()) {
      // Another issue is shown by now. What is kept may be newer.
      if (loadBasedDraft(at, 'description')?.text === text) clearBasedDraft(at, 'description');
      return;
    }
    descEditor?.flush();
    if (descDraft === text && !descEditor?.isWaiting()) return stopDesc();
    // What was written since is not saved: go on from what is.
    if (now.description?.trimEnd() === text.trimEnd()) {
      descBase = now.updated_at;
      descBaseText = now.description ?? '';
      conflict = null;
    }
    descRestored = false;
    keepDesc(descDraft);
    saved(at, { detail: STILL_UNSAVED });
  } catch (e) {
    const current = e?.status === 409 ? e.problem?.current : null;
    if (current) issueStore.put(current);
    if (!here()) {
      if (current) toast.error(`${at} wasn't saved: someone else changed it too. What you wrote is kept in this tab.`);
      else failToast(`${at} wasn't updated`, e);
    } else if (current) {
      conflict = { by: conflict?.by ?? null };
      showTheirs = true;
    } else {
      failToast(`${at} wasn't updated`, e, () => here() && saveDesc(text));
    }
  } finally {
    if (savingDesc === at) savingDesc = '';
  }
}

/** Keep my text: their version becomes the base, so saving replaces it knowingly. */
async function keepMine() {
  const { key } = issue;
  try {
    await issueStore.full(key);
  } catch (e) {
    if (!left) failToast(`The description of ${key} didn't load`, e);
    return;
  }
  if (left || issue?.key !== key || !conflict || descUnknown) return;
  descBase = issue.updated_at;
  descBaseText = issue.description ?? '';
  conflict = null;
  showTheirs = false;
  // Back to the text (the banner and its buttons are gone), ready for ⌘↵.
  tick().then(() => descEditor?.focus());
}

  function takeTheirs() {
    stopDesc();
  }

  // Is there a location to show above the title (side panel, or a parent)?
  /** The headings of its parts follow that of the issue. */
  const level = $derived(mode === 'page' ? 2 : 3);
  const hasTrail = $derived(mode === 'panel' || !!issue?.parent);

  function copyLink() {
    copyText(`${location.origin}/issues/${issue.key}`, `Copied a link to ${issue.key}`);
  }

  const unsent = $derived(confirmDelete && draftFields(issueKey).length > 0);
  async function doDelete() {
    deleting = true;
    try {
      await api.delete(`/issues/${encodeURIComponent(issue.key)}`);
      const { key } = issue;
      confirmDelete = false;
      // The editors go first, with their last words; then all that was kept.
      flushSync(() => gone('deleted', session.user?.id));
      draftFields(key).forEach((field) => clearBasedDraft(key, field));
      descFor = '';
      toast.success(`Deleted ${key}`);
      if (mode === 'panel') onclose?.();
      else navigate(`/projects/${encodeURIComponent(projectKey)}`);
    } catch (e) {
      failToast(`${issueKey} wasn't deleted`, e);
    } finally {
      deleting = false;
    }
  }

  const autofocus = (node) => {
    node.focus();
    node.select();
  };
</script>

<article class="detail is-{mode}" aria-labelledby={headingId} bind:this={root}>
  <div class="visually-hidden" aria-live="polite" aria-atomic="true">{announce}</div>

  {#if status === 'loading' && !issue}
    <div class="pad">
      <Skeleton width="160px" />
      <div style="height:14px"></div>
      <Skeleton width="70%" height="28px" />
      <div style="height:24px"></div>
      <Skeleton lines={5} />
    </div>
  {:else if status === 'off'}
    <div class="pad">
      <TicketsOff {projectKey} name={meta.project?.name} isAdmin={meta.isAdmin} level={mode === 'page' ? 1 : 2} onclose={mode === 'panel' ? onclose : undefined} />
      <KeptTexts {issueKey} why="It can’t be saved while issues are off." />
    </div>
  {:else if ['deleted', 'noaccess', 'missing', 'error'].includes(status)}
    {@const gone = {
      deleted: { icon: 'trash', title: deletedBy ? `${deletedBy} deleted ${issueKey}` : `${issueKey} was deleted`, body: 'It was deleted while you were looking at it.' },
      noaccess: { icon: 'lock', title: 'You no longer have access to this project', body: `You were removed from ${projectKey}, or it became private. Ask a project admin if you still need it.` },
      missing: { icon: 'search', title: `No issue ${issueKey}`, body: 'It may have been deleted or moved, or you might not have access.' },
      error: { icon: 'alert', title: `${issueKey} didn't load`, body: error },
    }[status]}
    <div class="pad">
      <EmptyState level={mode === 'page' ? 1 : 2} icon={gone.icon} title={gone.title}>
        {gone.body}
        {#snippet actions()}
          {#if mode === 'panel'}<Button variant="primary" onclick={() => onclose?.()}>Close</Button>{/if}
          {#if status !== 'noaccess'}<Button href="/projects/{encodeURIComponent(projectKey)}">Go to {projectKey}</Button>{:else}<span class="again"><Button icon="refresh" onclick={() => meta.recheck()}>Check again</Button></span><Button href="/projects">See your projects</Button>{/if}
        {/snippet}
      </EmptyState>
      {#if status !== 'error'}<KeptTexts {issueKey} why="It can’t be saved here any more." />{/if}
    </div>
  {:else if issue}
    {#snippet tools()}
      <div class="tools">
        <IconButton icon="link" label="Copy link" size="sm" onclick={copyLink} />
        {#if mode === 'panel'}
          <IconButton icon="maximize" label="Open full page" size="sm" onclick={() => navigate(`/issues/${encodeURIComponent(issue.key)}`)} />
        {/if}
        {#if canDelete}
          <Menu label="More actions for {issue.key}" items={[{ label: 'Delete issue', icon: 'trash', danger: true, onSelect: () => (confirmDelete = true) }]}>
            {#snippet trigger()}<span class="more"><Icon name="more" size={18} /></span>{/snippet}
          </Menu>
        {/if}
        {#if mode === 'panel'}
          <IconButton icon="x" label="Close" shortcut="Esc" size="sm" onclick={() => onclose?.()} />
        {/if}
      </div>
    {/snippet}
    <!-- The location trail (in the side panel, or under a parent) with the tools beside it; on a full page without a parent the tools sit on the title row instead of a row of their own. -->
    {#if hasTrail}
    <header class="top">
      <nav class="trail" aria-label="Issue location">
        {#if meta.project && mode === 'panel'}
          <a href="/projects/{encodeURIComponent(meta.project.key)}" class="proj"><ProjectSwatch project={meta.project} size={18} />{meta.project.name}</a>
          <Icon name="chevron-right" size={14} />
        {/if}
        {#if issue.parent}
          <a href="/issues/{encodeURIComponent(issue.parent.key)}" class="mono">{issue.parent.key}</a>
          <Icon name="chevron-right" size={14} />
        {/if}
        {#if mode === 'panel' || issue.parent}<span class="keyline"><TypeIcon type={issue.type} size={15} /><span class="mono key">{issue.key}</span></span>{/if}
      </nav>
      {@render tools()}
    </header>
    {/if}

    <div class="title" class:flash={flashed.has('summary')} class:with-tools={!hasTrail}>
      {#if editingSummary}
        <input class="summary-input" aria-label="Summary" bind:value={summaryDraft} maxlength="255" onkeydown={onSummaryKey} onblur={saveSummary} {@attach autofocus} />
      {:else}
        <svelte:element this={mode === 'page' ? 'h1' : 'h2'} id={headingId} tabindex="-1" class="summary">
          {#if canEdit}
            <button type="button" class="summary-btn" onclick={startSummary} aria-label="Edit summary: {issue.summary}">{issue.summary}</button>
          {:else}{issue.summary}{/if}
        </svelte:element>
      {/if}
      {#if !hasTrail}{@render tools()}{/if}
    </div>

    <div class="body">
      <div class="main">
        <section class="desc" class:flash={flashed.has('description')} aria-label="Description">
          {#if editingDesc}
            {#if conflict}
              <ConflictNote by={conflict.by} bind:open={showTheirs} onkeep={keepMine} ontake={takeTheirs}>
                {#if descUnknown}<Skeleton lines={3} />{:else}<Markdown project={issue.project_key} source={issue.description} empty="They cleared the description." />{/if}
              </ConflictNote>
            {:else if descRestored}
              <p class="restored"><Icon name="refresh" size={14} />Restored your unsaved draft.</p>
            {/if}
            <RichEditor bind:this={descEditor} project={issue.project_key} bind:value={descDraft} ondraft={keepDesc} label="Description" autofocus saving={savingDesc === issue.key} onsave={saveDesc} oncancel={cancelDesc} />
          {:else if issue.description === undefined}
            <Skeleton lines={3} />
          {:else}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (the keyboard way is the Edit button and `e`) -->
            <div class="desc-view" class:editable={canEdit && !!issue.description} onclick={onDescClick}>
              <Markdown project={issue.project_key} source={issue.description} empty={canEdit ? '' : 'No description.'} />
              {#if canEdit}
                {#if issue.description}
                  <IconButton icon="pencil" size="sm" label="Edit description" class="desc-edit" onclick={startDesc} />
                {:else}
                  <button type="button" class="add-desc" onclick={startDesc}>Add a description…</button>
                {/if}
              {/if}
            </div>
            <KeptDraft draft={issue.key} load={(key) => keptText(key, 'description')} clear={(key) => clearBasedDraft(key, 'description')} what="Your description" of="the description" {why} oncontinue={canEdit ? startDesc : undefined} />
          {/if}
        </section>

        <SubIssues {issue} {meta} {level} rev={subsRev} />
        <Links {issue} {meta} {level} rev={linksRev} />
        <MentionedIn path="/issues/{encodeURIComponent(issue.key)}/pages" project={projectId} {level} />
        <Timeline bind:this={timeline} {issue} {meta} {level} {why} rev={activityRev} />
      </div>

      <aside class="side" aria-label="Fields">
        {#if meta.status === 'ready'}
          <Fields bind:this={fields} {issue} {meta} {flashed} {watchersRev} />
          {#if writesPaused()}
            <div class="readonly"><PausedNote /></div>
          {:else if !canEdit && meta.project}
            <p class="readonly">
              <Icon name="eye" size={14} />{meta.project.is_archived ? 'This project is archived, so its issues are read-only.' : 'You can view this issue but not change it.'}
            </p>
          {/if}
        {:else}
          <Skeleton lines={6} />
        {/if}
      </aside>
    </div>
  {/if}
</article>

<Dialog bind:open={confirmDelete} title="Delete {issue?.key}?" size="sm" description="The issue, its comments and its history are removed for everyone. Sub-issues are detached. This can't be undone.{unsent ? ' What you wrote here and did not save goes too.' : ''}">
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirmDelete = false)}>Keep it</Button>
    <Button variant="danger" loading={deleting} onclick={doDelete}>Delete issue</Button>
  {/snippet}
</Dialog>

<style>
  /* Beside a screen that offers the same, it is there only where it covers that. */
  @media (min-width: 901px) {
    .is-panel .again {
      display: none;
    }
  }
  .detail {
    container-type: inline-size;
    min-width: 0;
  }
  .pad {
    padding: var(--space-6);
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .trail {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    min-width: 0;
    color: var(--text-faint);
    font-size: var(--text-sm);
  }
  .trail a {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    color: var(--text-muted);
    text-decoration: none;
    white-space: nowrap;
  }
  .trail a:hover {
    color: var(--text);
  }
  .proj {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .keyline {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  .key {
    color: var(--text);
    font-weight: var(--weight-semibold);
  }
  .tools {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex: none;
  }
  .more {
    display: grid;
    place-items: center;
    width: var(--control-sm);
    height: var(--control-sm);
    color: var(--text-muted);
  }
  .title {
    margin: 0 0 var(--space-5) calc(-1 * var(--space-2));
    border-radius: var(--radius-sm);
  }
  .title.with-tools {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
  }
  .title.with-tools > :first-child {
    flex: 1;
    min-width: 0;
  }
  .title.with-tools .tools {
    margin-top: var(--space-1-5);
  }
  .summary {
    font-size: var(--text-2xl);
    letter-spacing: -0.02em;
    padding: var(--space-1) var(--space-2);
    overflow-wrap: anywhere;
  }
  .is-page .summary {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  /* Focus lands on the title when an issue opens; that needs no ring. */
  .summary[tabindex='-1']:focus {
    outline: none;
  }
  .summary-btn {
    all: unset;
    cursor: text;
    border-radius: var(--radius-sm);
  }
  .summary-btn:hover {
    background: var(--surface-2);
    box-shadow: 0 0 0 var(--space-1) var(--surface-2);
  }
  .summary-btn:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 4px;
  }
  .summary-input {
    width: 100%;
    padding: var(--space-1) var(--space-2);
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
    background: var(--surface);
    font-family: var(--font-display);
    font-size: var(--text-2xl);
    font-weight: var(--weight-bold);
    letter-spacing: -0.02em;
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .is-page .summary-input {
    font-size: var(--text-3xl);
  }
  .summary-input:focus-visible {
    outline: none;
  }
  .body {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-6);
  }
  .side {
    order: -1;
  }
  @container (min-width: 760px) {
    .body {
      grid-template-columns: minmax(0, 1fr) 300px;
      gap: var(--space-8);
      align-items: start;
    }
    .side {
      order: 0;
      position: sticky;
      top: calc(var(--topbar-height) + var(--space-4));
      padding: var(--space-4);
      border: 1px solid var(--border);
      border-radius: var(--radius-lg);
      background: var(--surface);
    }
  }
  .main {
    display: grid;
    /* One column that never grows past the page: long code and links scroll or wrap inside it. */
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-8);
    min-width: 0;
    align-content: start;
  }
  .desc {
    border-radius: var(--radius-md);
  }
  .desc-view {
    position: relative;
  }
  .desc-view.editable {
    cursor: text;
    border-radius: var(--radius-sm);
  }
  .desc-view.editable:hover {
    background: var(--surface-2);
    box-shadow: 0 0 0 var(--space-2) var(--surface-2);
  }
  .desc-view :global(.desc-edit) {
    position: absolute;
    top: -4px;
    right: 0;
    opacity: 0;
  }
  /* The bar of a file shown first has buttons there. */
  .desc-view:has(:global(.markdown > .md-shown:first-child)) {
    padding-top: var(--control-sm);
  }
  .desc-view:hover :global(.desc-edit),
  .desc-view :global(.desc-edit:focus-visible) {
    opacity: 1;
  }
  @media (hover: none) {
    .desc-view :global(.desc-edit) {
      opacity: 1;
    }
  }
  .add-desc {
    width: 100%;
    padding: var(--space-3);
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-md);
    background: none;
    color: var(--text-muted);
    text-align: left;
    cursor: text;
  }
  .add-desc:hover {
    border-color: var(--control-border);
    color: var(--text);
  }
  .restored {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-bottom: var(--space-2);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .readonly {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-top: var(--space-3);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .flash {
    animation: patina 2.4s var(--ease-out);
  }
  @keyframes patina {
    0%,
    30% {
      background: var(--accent-soft);
    }
  }
</style>
