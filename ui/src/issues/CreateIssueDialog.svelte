<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Fast issue creation: `c` anywhere, or "Create issue" in the palette.
  // Type a summary and press Enter; pick type, status, assignee, priority and
  // labels without leaving the keyboard. "Create another" keeps the dialog
  // open with the same choices for a quick run of issues.
  import { tick, untrack } from 'svelte';
  import Dialog from '../components/Dialog.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Avatar from '../components/Avatar.svelte';
  import Icon from '../components/Icon.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import PickButton from './PickButton.svelte';
  import KeptDraft from '../components/KeptDraft.svelte';
  import Textarea from '../components/Textarea.svelte';
  import { loadEditor } from '../editor/late.js';
  import HeldSave from '../uploads/HeldSave.svelte';
  import TypeIcon from './TypeIcon.svelte';
  import PriorityIcon from './PriorityIcon.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { inWords } from '../lib/text.js';
  import { STILL_UNSAVED, saveBasedDraft } from '../lib/drafts.js';
  import { focusFirstInvalid } from '../lib/forms.js';
  import { pickCreateProject } from '../lib/home.js';
  import { canCreateIssues, visibilityOf } from '../lib/projects.js';
  import { issueUi, rememberProject } from '../state/issueUi.svelte.js';
  import { confirmState } from '../state/confirm.svelte.js';
  import { askDiscard, watchUnsaved } from '../state/leaveGuard.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { projectMeta } from '../state/projectMeta.svelte.js';
  import { projects, loadProjects } from '../state/projects.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { assigneeItems, ensureAssignable, loadPeople } from '../state/people.svelte.js';
  import { issueStore, priorityOf, errorText, failToast } from '../state/issues.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { homeOf } from '../pages/cards.js';
  import { statusItems, typeItems, priorityItems, labelItems, validLabel } from './pickerItems.js';

  let open = $state(false);
  let projectKey = $state('');
  /** The project the dialog was opened for (the current screen's), if any. */
  let requested = '';
  /** The project or space of the page that the text is from. @type {{ key: string|null, name: string } | null} */
  let from = $state(null);
  /** What it was opened with: nobody typed that. */
  let given = $state({ summary: '', description: '' });
  /** Who opened it wants to know of each issue. @type {((issue: any) => void) | undefined} */
  let oncreated;
  let summary = $state('');
  let description = $state('');
  let typeId = $state(null);
  let statusId = $state(null);
  let assigneeId = $state(null);
  let priority = $state('medium');
  let labels = $state([]);
  let parent = $state('');
  let another = $state(false);
  let busy = $state(false);
  /** Counts the texts written here: an answer to an earlier one leaves this one alone. */
  let turn = 0;
  /** The project you were writing for and may not create issues in any more. */
  let ended = $state('');
  let errors = $state({});
  let count = $state(0);
  /** @type {HTMLFormElement} */ let form = $state();
  /** @type {HTMLInputElement} */ let summaryInput = $state();
  let editor = $state();

  const meta = $derived(projectKey ? projectMeta(projectKey) : null);
  const creatable = $derived(projects.items.filter(canCreateIssues));
  const target = $derived(creatable.find((p) => p.key === projectKey));
  /** The text goes to other readers: nobody sends it there by accident. */
  const away = $derived(!!from && projectKey !== from.key);
  const type = $derived(meta?.types.find((t) => t.id === typeId));
  const status = $derived(meta?.statuses.find((s) => s.id === statusId));
  const assignee = $derived(assigneeId ? (meta?.user(assigneeId) ?? null) : null);

  /** The project to start with; none for a text from a place that takes no issues. */
  const pick = () => (from && !creatable.some((p) => p.key === from.key) ? '' : pickCreateProject({ requested, last: issueUi.lastProject, creatable }));
  const askWhere = () => /** @type {HTMLElement} */ (form?.querySelector('.where button'))?.focus();
  function onkeydown(e) {
    if (!away || e.key !== 'Enter' || e.metaKey || e.ctrlKey || e.isComposing || e.target !== summaryInput) return;
    e.preventDefault();
    if (projectKey) /** @type {HTMLElement} */ (document.querySelector('[type=submit][form=create-issue]')).focus();
    else askWhere();
  }

  // The dialog is there at once. The editor comes after the first screen, or
  // when the dialog opens; until then the description is a plain field.
  const SOON = 2000;
  let RichEditor = $state.raw(null);
  let isPlain = $state(false);
  /** @type {HTMLElement} */ let plain = $state();
  $effect(() => {
    if (RichEditor || !(open || creatable.length)) return;
    const timer = setTimeout(() => loadEditor().then(change, () => (isPlain = open)), open ? 0 : SOON);
    return () => clearTimeout(timer);
  });
  /** Put the editor in place of the plain field, unless someone writes in the middle of it. */
  function change(Editor) {
    const field = plain?.querySelector('textarea');
    const has = !!field && field === document.activeElement;
    if (has && (composing || field.selectionEnd < field.value.length)) return field.addEventListener('blur', () => change(Editor), { once: true });
    RichEditor = Editor;
    if (has) tick().then(() => editor?.focus());
  }
  let composing = false;

  // Open from the shared request (shortcut, palette, "add sub-issue").
  $effect(() => {
    const req = issueUi.create;
    if (!req) return;
    issueUi.create = null;
    loadProjects();
    loadPeople();
    from = req.from ?? null;
    requested = from?.key ?? req.projectKey ?? '';
    projectKey = untrack(pick);
    ended = '';
    given = { summary: req.summary ?? '', description: req.description ?? '' };
    ({ summary, description } = given);
    ({ oncreated } = req);
    labels = [];
    parent = req.parent ?? '';
    statusId = req.statusId ?? null;
    typeId = req.typeId ?? null;
    assigneeId = null;
    priority = 'medium';
    errors = {};
    count = 0;
    open = true;
  });

  // Only projects you can create in: fall back to the first one when the
  // requested project (e.g. the one you are viewing) is not among them.
  $effect(() => {
    if (!open || !creatable.length || target) return;
    // Never quietly into another project than the one it was written for.
    if (untrack(() => projectKey && (dirty || away))) ended = projectKey;
    projectKey = pick();
  });

  // Defaults from the project: first standard type and first status.
  $effect(() => {
    if (!meta) return;
    meta.load().then(() => {
      if (!meta.types.some((t) => t.id === typeId)) typeId = (meta.types.find((t) => t.level === 0) ?? meta.types[0])?.id ?? null;
      if (!meta.statuses.some((s) => s.id === statusId)) statusId = meta.statuses[0]?.id ?? null;
    });
  });

  const knownLabels = $derived(open ? issueStore.knownLabels() : []);

  /** Typed something? Then closing asks first. */
  const dirty = $derived(!!editor?.isWaiting() || [[summary, given.summary], [description, given.description]].some(([now, was]) => now.trim() && now.trim() !== was.trim()));

  $effect(() => watchUnsaved(() => (editor?.flush(), open && dirty)));

  async function requestClose() {
    editor?.flush();
    if (dirty && !(await askDiscard({ title: 'Discard this issue?', sent: busy, files: editor?.missing() }))) return;
    turn++;
    busy = false;
    summary = description = '';
    open = false;
  }

  async function submit(e) {
    e?.preventDefault();
    if (away && !projectKey) return askWhere();
    if (busy || !meta) return;
    editor?.flush();
    if (!summary.trim()) {
      errors = { summary: ['is required'] };
      return focusFirstInvalid(form);
    }
    const mine = turn;
    // Files on their way: the editor says so, and lets people decide.
    if (editor && !(await editor.ready())) return;
    if (busy || mine !== turn) return;
    const project = projectKey;
    const tell = oncreated;
    busy = true;
    errors = {};
    try {
      if (!(await ensureAssignable(meta, assigneeId))) return;
      const body = {
        summary: summary.trim(),
        description,
        type_id: typeId ?? undefined,
        status_id: statusId ?? undefined,
        priority,
        assignee_id: assigneeId ?? undefined,
        labels,
        parent: parent || undefined,
      };
      const issue = issueStore.put(await api.post(`/projects/${encodeURIComponent(project)}/issues`, body));
      rememberProject(project);
      tell?.(issue);
      const toOpen = { action: { label: 'Open', run: () => navigate(`/issues/${encodeURIComponent(issue.key)}`) } };
      if (mine !== turn) return void toast.success(`Created ${issue.key}`, toOpen);
      count += 1;
      // What was written since it was sent waits at the new issue.
      editor?.flush();
      const more = description.trim() && description.trimEnd() !== body.description.trimEnd();
      if (more) saveBasedDraft(issue.key, 'description', description, { updatedAt: issue.updated_at, text: issue.description ?? '' });
      const late = editor?.missing() ?? [];
      toast.success(`Created ${issue.key}${more ? `. ${STILL_UNSAVED}` : ''}${late.length ? `. Without ${inWords(late)}: add ${late.length === 1 ? 'it' : 'them'} there.` : ''}`, toOpen);
      if (another) {
        from = null;
        summary = '';
        // First, or the new description would keep the focus.
        summaryInput?.focus();
        if (editor) editor.startFrom('');
        else description = '';
      } else open = false;
    } catch (err) {
      if (mine === turn && err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        focusFirstInvalid(form);
      } else failToast(`The issue wasn't created`, err);
    } finally {
      if (mine === turn) busy = false;
    }
  }

</script>

<svelte:window
  onkeydown={(e) => {
    // ⌘/Ctrl+Enter creates from anywhere in the dialog, footer included.
    if (open && e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      form?.requestSubmit();
    } else if (open && e.key === 'Escape' && !e.defaultPrevented && !confirmState.request && (editor?.flush(), dirty)) {
      // Pickers and editors handle their own Escape first.
      e.preventDefault();
      if (editor?.held()) editor.held().stay();
      else requestClose();
    }
  }}
/>

<Dialog bind:open dismissible={!dirty} title="Create issue" size="lg" class="create-issue">
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions (Enter in the summary) -->
  <form bind:this={form} id="create-issue" class="form" onsubmit={submit} {onkeydown} novalidate>
    <div class="where">
      {#if creatable.length > 1 || away}
        <PickButton
          variant="chip"
          label="Project"
          items={creatable.map((p) => ({ id: p.key, label: p.name, hint: p.key }))}
          value={projectKey}
          describedby={away ? 'goes-to' : undefined}
          onselect={(k) => ((projectKey = k), (ended = ''))}
        >
          <Icon name="projects" size={15} />{target?.name ?? 'Choose a project'}
        </PickButton>
      {:else if meta?.project}
        <span class="proj"><Icon name="projects" size={15} />{meta.project.name}</span>
      {/if}
      {#if parent}<span class="parent"><Icon name="subtask" size={15} />Sub-issue of <span class="mono">{parent}</span></span>{/if}
    </div>

    {#if !creatable.length && projects.status === 'ready'}
      <p class="muted">You need to be a member of a project to create issues in it.</p>
      <KeptDraft draft={projectKey} load={() => (dirty ? { title: summary, body: description } : null)} clear={() => (summary = description = '')} why="You can’t create this issue any more." />
    {:else}
      {#if ended}<p class="error" role="alert">You can’t create issues in {ended} any more.{#if target}{' '}This one now goes to {homeOf({ project: target, space: null })}.{/if}</p>{/if}
      <div role="status">
        {#if away}
          <p class="notice" id="goes-to">
            <Icon name="alert" size={16} />
            {#if target}
              <span>This text, with the title of its page, goes from {from.name} to <strong>{homeOf({ project: target, space: null })}</strong>. {target.visibility === 'private' ? 'The members of that project' : visibilityOf(target.visibility).label} can read it there.</span>
            {:else}
              <span>This text is from {from.name}. Choose the project where the issue goes.</span>
            {/if}
          </p>
        {/if}
      </div>
      <Input
        bind:ref={summaryInput}
        bind:value={summary}
        label="Summary"
        hideLabel
        placeholder="What needs doing?"
        error={errors.summary}
        maxlength={255}
        readonly={busy}
        autofocus
        class="summary"
      />

      <div class="chips" role="group" aria-label="Issue fields" inert={busy}>
        {#if meta}
          <PickButton variant="chip" label="Type" items={typeItems(meta.types)} value={typeId} onselect={(v) => (typeId = v)}>
            {#if type}<TypeIcon {type} tip={false} />{type.name}{:else}Type{/if}
          </PickButton>
          <PickButton variant="chip" label="Status" items={statusItems(meta.statuses)} value={statusId} onselect={(v) => (statusId = v)}>
            {#if status}<Lozenge category={status.category} dotColor={status.color}>{status.name}</Lozenge>{:else}Status{/if}
          </PickButton>
          <PickButton variant="chip" label="Assignee" items={assigneeItems(meta, session.user)} value={assigneeId} onselect={(v) => (assigneeId = v)}>
            {#if assignee}<Avatar user={assignee} size={18} decorative />{assignee.display_name || assignee.username}{:else}<Icon name="user" size={15} />Unassigned{/if}
          </PickButton>
          <PickButton variant="chip" label="Priority" items={priorityItems()} value={priority} onselect={(v) => (priority = v)}>
            <PriorityIcon {priority} size={15} />{priorityOf(priority).label}
          </PickButton>
          <PickButton
            variant="chip"
            label="Labels"
            multi
            items={labelItems([...new Set([...knownLabels, ...labels])])}
            value={labels}
            create={(t) => (validLabel(t) ? { id: t, label: t } : null)}
            placeholder="Find or add a label…"
            emptyText="Type to add a label"
            onselect={(v) => (labels = v)}
          >
            <Icon name="tag" size={15} />{labels.length ? labels.join(', ') : 'Labels'}
          </PickButton>
        {/if}
      </div>
      {#if errors.labels || errors.assignee_id || errors.type_id || errors.status_id || errors.parent}
        <p class="error" role="alert">{[errors.labels, errors.assignee_id, errors.type_id, errors.status_id, errors.parent].flat().filter(Boolean).join(' ')}</p>
      {/if}

      {#if RichEditor}
        <RichEditor bind:this={editor} project={projectKey} bind:value={description} label="Description" saveLabel="Create" hideActions minRows={5} error={errors.description?.join(' ')} />
      {:else}
        <div bind:this={plain} oncompositionstart={() => (composing = true)} oncompositionend={() => (composing = false)}>
          <Textarea bind:value={description} label="Description" hideLabel placeholder="Add details…" rows={6} error={errors.description} hint={isPlain ? 'The rich editor could not be loaded. This is the Markdown text.' : undefined} />
        </div>
      {/if}
    {/if}
  </form>
  {#snippet footer()}
    <label class="another">
      <input type="checkbox" bind:checked={another} />
      Create another
      {#if count && another}<span class="muted">({count} created)</span>{/if}
    </label>
    <Button variant="ghost" onclick={requestClose}>Cancel</Button>
    <Button variant="primary" type="submit" form="create-issue" loading={busy} disabled={(!meta && !away) || !creatable.length || writesPaused()}>{away && target ? `Create in ${target.key}` : 'Create issue'}</Button>
    <HeldSave held={editor?.held() ?? null} />
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .where {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .proj,
  .parent {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  .notice {
    display: flex;
    gap: var(--space-2);
    margin: 0;
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    color: var(--text);
    font-size: var(--text-sm);
  }
  .notice :global(.icon) {
    flex: none;
    margin-top: 2px;
    color: var(--warn);
  }
  /* Without a notice it takes no room, and it is there to be heard. */
  .form > [role='status'] {
    display: contents;
  }
  .form :global(.summary input) {
    height: 46px;
    font-family: var(--font-display);
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    letter-spacing: -0.01em;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .chips :global(.pick) {
    max-width: 240px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .error {
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .another {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    margin-right: auto;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .another input {
    accent-color: var(--accent-solid);
  }
</style>
