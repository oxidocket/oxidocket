<script>
  // One issue, everything about it, editable in place. Used as the side
  // panel over the project list and as the full page at /issues/KEY-123
  // (boards can embed it too). Stays live over SSE: changes by others flash
  // the fields they touched and are announced to screen readers.
  import Button from '../../components/Button.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Menu from '../../components/Menu.svelte';
  import Icon from '../../components/Icon.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import ProjectSwatch from '../../components/ProjectSwatch.svelte';
  import TypeIcon from '../TypeIcon.svelte';
  import Markdown from '../Markdown.svelte';
  import MarkdownEditor from '../MarkdownEditor.svelte';
  import Fields from './Fields.svelte';
  import SubIssues from './SubIssues.svelte';
  import Links from './Links.svelte';
  import Timeline from './Timeline.svelte';
  import { api } from '../../lib/api.js';
  import { copyText } from '../../lib/clipboard.js';
  import { fieldsPhrase } from '../../lib/activityText.js';
  import { ISSUE_KEYS } from '../../lib/issueKeys.js';
  import { editIssue, errorText, issueStore } from '../../state/issues.svelte.js';
  import { projectMeta } from '../../state/projectMeta.svelte.js';
  import { issueUi } from '../../state/issueUi.svelte.js';
  import { live } from '../../state/live.svelte.js';
  import { navigate, page } from '../../state/nav.svelte.js';
  import { registerCommands } from '../../state/registry.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ issueKey: string, mode?: 'page'|'panel', onclose?: () => void, headingId?: string }} */
  let { issueKey, mode = 'page', onclose, headingId = 'issue-title' } = $props();

  let issue = $state.raw(null);
  /** @type {'loading'|'ready'|'missing'|'deleted'|'error'} */
  let status = $state('loading');
  let error = $state('');
  let revs = $state({ activity: 0, links: 0, watchers: 0, subs: 0 });
  let flashed = $state(new Set());
  let announce = $state('');
  let editingSummary = $state(false);
  let summaryDraft = $state('');
  let editingDesc = $state(false);
  let descDraft = $state('');
  let savingDesc = $state(false);
  let confirmDelete = $state(false);
  let deleting = $state(false);
  /** @type {any} */ let fields = $state();
  /** @type {any} */ let timeline = $state();

  const projectKey = $derived(issueKey.split('-')[0].toUpperCase());
  const meta = $derived(projectMeta(projectKey));
  const canEdit = $derived(meta.canEdit);
  const canDelete = $derived(canEdit && (meta.isAdmin || issue?.reporter?.id === session.user?.id));

  // Load (and reload when the key changes, e.g. j/k in the panel).
  $effect(() => {
    const key = issueKey;
    const cached = issueStore.get(key);
    issue = cached ?? null;
    status = cached ? 'ready' : 'loading';
    editingSummary = editingDesc = false;
    meta.load();
    issueStore
      .refresh(key)
      .then((i) => {
        if (key !== issueKey) return;
        issue = i;
        status = 'ready';
      })
      .catch((e) => {
        if (key !== issueKey) return;
        status = e?.status === 404 ? 'missing' : 'error';
        error = e?.message ?? '';
      });
  });

  $effect(() => meta.follow());

  // Edits made anywhere (list, other tabs via SSE) show here.
  $effect(() =>
    issueStore.subscribe((id, view) => {
      if (id !== issue?.id) return;
      if (view) issue = view;
    }),
  );

  $effect(() => {
    issueUi.contextProject = projectKey;
    if (mode === 'page' && issue) page.title = `${issue.key} ${issue.summary}`;
  });

  const bump = (...names) => {
    const next = { ...revs };
    for (const n of names) next[n] += 1;
    revs = next;
  };

  function flash(fieldNames) {
    flashed = new Set([...flashed, ...fieldNames]);
    setTimeout(() => (flashed = new Set([...flashed].filter((f) => !fieldNames.includes(f)))), 2400);
  }

  const who = (id) => {
    const u = meta.user(id);
    return u ? u.display_name || u.username : 'Someone';
  };

  /** The issue is gone: show that, and stop following its topic. */
  function gone(why) {
    status = why;
    if (issue) issueStore.remove(issue.id);
    issue = null;
  }

  // Live updates for this issue.
  $effect(() => {
    const id = issue?.id;
    const key = issue?.key;
    if (!id) return;
    return live.subscribe([`issue:${id}`], (ev) => {
      const d = ev.data ?? {};
      const other = d.actor_id && d.actor_id !== session.user?.id;
      switch (ev.kind) {
        case 'issue.updated':
          issueStore.refresh(key).catch(() => {});
          bump('activity');
          if (d.fields?.includes('parent') || d.fields?.includes('type')) bump('subs');
          if (other) {
            flash(d.fields ?? []);
            announce = `${who(d.actor_id)} changed ${fieldsPhrase(d.fields)} of ${key}`;
          }
          break;
        case 'comment.created':
        case 'comment.updated':
        case 'comment.deleted':
          bump('activity');
          if (other && ev.kind === 'comment.created') announce = `${who(d.actor_id)} commented on ${key}`;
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
          gone('deleted');
          break;
        case 'resync':
          issueStore.refresh(key).catch(() => {});
          bump('activity', 'links', 'watchers', 'subs');
          break;
        case 'revoked':
          // The stream stopped: still visible? (Deleting an issue revokes its topic.)
          issueStore.refresh(key).catch((e) => e?.status === 404 && gone('deleted'));
          break;
        default:
      }
    });
  });

  // Shortcuts act on this issue (they override the list's while it's open).
  $effect(() => {
    if (status !== 'ready') return;
    const group = 'Open issue';
    const field = (id, title, keys, name) => ({ id, title, group, keys, icon: 'pencil', palette: !!canEdit, run: () => canEdit && fields?.show(name) });
    return registerCommands([
      field('issue-status', 'Change status', ISSUE_KEYS.status, 'status'),
      field('issue-assign', 'Change assignee', ISSUE_KEYS.assign, 'assignee'),
      field('issue-priority', 'Change priority', ISSUE_KEYS.priority, 'priority'),
      field('issue-labels', 'Change labels', ISSUE_KEYS.labels, 'labels'),
      { id: 'issue-assign-me', title: 'Assign to me', group, keys: ISSUE_KEYS.assignMe, icon: 'user', palette: !!canEdit, run: () => canEdit && fields?.assignToMe() },
      { id: 'issue-comment', title: 'Comment', group, keys: ISSUE_KEYS.comment, icon: 'message', run: () => timeline?.focusComposer() },
      { id: 'issue-copy-link', title: `Copy link to ${issue?.key}`, group, icon: 'link', run: copyLink },
    ]);
  });

  async function saveSummary() {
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

  function startDesc() {
    if (!canEdit) return;
    descDraft = issue.description ?? '';
    editingDesc = true;
  }

  async function saveDesc(text) {
    savingDesc = true;
    const ok = await editIssue(issue.key, { description: text }, { description: text });
    savingDesc = false;
    if (ok) editingDesc = false;
  }

  function copyLink() {
    copyText(`${location.origin}/issues/${issue.key}`, `Copied a link to ${issue.key}`);
  }

  async function doDelete() {
    deleting = true;
    try {
      await api.delete(`/issues/${encodeURIComponent(issue.key)}`);
      const key = issue.key;
      issueStore.remove(issue.id);
      confirmDelete = false;
      toast.success(`Deleted ${key}`);
      if (mode === 'panel') onclose?.();
      else navigate(`/projects/${encodeURIComponent(projectKey)}`);
    } catch (e) {
      toast.error(`${issue.key} wasn't deleted: ${errorText(e)}`);
    } finally {
      deleting = false;
    }
  }

  const autofocus = (node) => {
    node.focus();
    node.select();
  };
</script>

<article class="detail is-{mode}" aria-labelledby={headingId}>
  <div class="visually-hidden" aria-live="polite" aria-atomic="true">{announce}</div>

  {#if status === 'loading' && !issue}
    <div class="pad">
      <Skeleton width="160px" />
      <div style="height:14px"></div>
      <Skeleton width="70%" height="28px" />
      <div style="height:24px"></div>
      <Skeleton lines={5} />
    </div>
  {:else if status === 'missing' || status === 'deleted' || status === 'error'}
    <div class="pad">
      <EmptyState
        level={mode === 'page' ? 1 : 2}
        icon={status === 'error' ? 'alert' : 'search'}
        title={status === 'deleted' ? `${issueKey} was deleted` : status === 'missing' ? `No issue ${issueKey}` : `${issueKey} didn't load`}
      >
        {status === 'missing' ? 'It may have been deleted or moved, or you might not have access.' : status === 'deleted' ? 'Someone deleted this issue while you were looking at it.' : error}
        {#snippet actions()}
          <Button href="/projects/{encodeURIComponent(projectKey)}">Go to {projectKey}</Button>
        {/snippet}
      </EmptyState>
    </div>
  {:else if issue}
    <header class="top">
      <nav class="trail" aria-label="Issue location">
        {#if meta.project}
          <a href="/projects/{encodeURIComponent(meta.project.key)}" class="proj"><ProjectSwatch project={meta.project} size={18} />{meta.project.name}</a>
          <Icon name="chevron-right" size={14} />
        {/if}
        {#if issue.parent}
          <a href="/issues/{encodeURIComponent(issue.parent.key)}" class="mono">{issue.parent.key}</a>
          <Icon name="chevron-right" size={14} />
        {/if}
        <span class="keyline"><TypeIcon type={issue.type} size={15} /><span class="mono key">{issue.key}</span></span>
      </nav>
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
    </header>

    <div class="title" class:flash={flashed.has('summary')}>
      {#if editingSummary}
        <input class="summary-input" aria-label="Summary" bind:value={summaryDraft} maxlength="255" onkeydown={onSummaryKey} onblur={saveSummary} {@attach autofocus} />
      {:else}
        <svelte:element this={mode === 'page' ? 'h1' : 'h2'} id={headingId} tabindex="-1" class="summary">
          {#if canEdit}
            <button type="button" class="summary-btn" onclick={startSummary} aria-label="Edit summary: {issue.summary}">{issue.summary}</button>
          {:else}{issue.summary}{/if}
        </svelte:element>
      {/if}
    </div>

    <div class="body">
      <div class="main">
        <section class="desc" class:flash={flashed.has('description')} aria-label="Description">
          {#if editingDesc}
            <MarkdownEditor bind:value={descDraft} label="Description" autofocus saving={savingDesc} onsave={saveDesc} oncancel={() => (editingDesc = false)} />
          {:else if issue.description === undefined}
            <Skeleton lines={3} />
          {:else}
            <div class="desc-view">
              <Markdown source={issue.description} empty={canEdit ? '' : 'No description.'} />
              {#if canEdit}
                {#if issue.description}
                  <IconButton icon="pencil" size="sm" label="Edit description" class="desc-edit" onclick={startDesc} />
                {:else}
                  <button type="button" class="add-desc" onclick={startDesc}>Add a description…</button>
                {/if}
              {/if}
            </div>
          {/if}
        </section>

        <SubIssues {issue} {meta} rev={revs.subs} />
        <Links {issue} {meta} rev={revs.links} />
        <Timeline bind:this={timeline} {issue} {meta} rev={revs.activity} />
      </div>

      <aside class="side" aria-label="Fields">
        {#if meta.status === 'ready'}
          <Fields bind:this={fields} {issue} {meta} {flashed} watchersRev={revs.watchers} />
          {#if !canEdit && meta.project}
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

<Dialog bind:open={confirmDelete} title="Delete {issue?.key}?" size="sm" description="The issue, its comments and its history are removed for everyone. Sub-issues are detached. This can't be undone.">
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirmDelete = false)}>Keep it</Button>
    <Button variant="danger" loading={deleting} onclick={doDelete}>Delete issue</Button>
  {/snippet}
</Dialog>

<style>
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
  .desc-view :global(.desc-edit) {
    position: absolute;
    top: -4px;
    right: 0;
    opacity: 0;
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
