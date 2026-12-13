<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The issue's fields, each editable in place. Edits are optimistic (see
  // editIssue). `show(field)` opens a field's picker from a shortcut.
  import Avatar from '../../components/Avatar.svelte';
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import PickButton from '../PickButton.svelte';
  import TypeIcon from '../TypeIcon.svelte';
  import PriorityIcon from '../PriorityIcon.svelte';
  import Watchers from './Watchers.svelte';
  import DatePicker from '../DatePicker.svelte';
  import { statusItems, typeItems, priorityItems, labelItems, validLabel } from '../pickerItems.js';
  import { editIssue, issueStore, priorityOf } from '../../state/issues.svelte.js';
  import { assigneeItems, loadPeople } from '../../state/people.svelte.js';
  import { setField } from '../actions.js';
  import { session } from '../../state/session.svelte.js';
  import { api } from '../../lib/api.js';
  import { formatDate, formatDateTime, relativeTime } from '../../lib/format.js';

  /** @type {{ issue: any, meta: any, flashed?: Set<string>, watchersRev?: number }} */
  let { issue, meta, flashed = new Set(), watchersRev = 0 } = $props();

  const canEdit = $derived(meta.canEdit);
  /** @type {Record<string, any>} */ const pickers = $state({});
  let parentOptions = $state([]);

  export function show(field) {
    if (field === 'assignee') loadPeople();
    pickers[field]?.show();
  }

  export function assignToMe() {
    const me = session.user;
    if (me && issue.assignee?.id !== me.id) setField(meta, issue, 'assignee', me.id);
  }

  const setStatus = (id) => setField(meta, issue, 'status', id);
  const setType = (id) => setField(meta, issue, 'type', id);
  const setAssignee = (id) => setField(meta, issue, 'assignee', id);
  const setPriority = (p) => setField(meta, issue, 'priority', p);
  const setLabels = (labels) => setField(meta, issue, 'labels', labels);

  let estimateError = $state('');
  /** Story points as typed: empty clears; 0-100000 in steps you choose. */
  function setEstimate(input) {
    const raw = input.value.trim().replace(',', '.');
    const v = raw === '' ? null : Number(raw);
    if (v !== null && (!Number.isFinite(v) || v < 0 || v > 100000)) {
      estimateError = 'Use a number from 0 to 100000.';
      return;
    }
    estimateError = '';
    input.value = v ?? '';
    if (v !== issue.estimate) editIssue(issue.key, { estimate: v }, { estimate: v });
  }
  function onEstimateKey(e) {
    if (e.key === 'Enter') e.currentTarget.blur();
    else if (e.key === 'Escape') {
      e.stopPropagation();
      e.currentTarget.value = issue.estimate ?? '';
      estimateError = '';
      e.currentTarget.blur();
    }
  }
  const setDue = (d) => editIssue(issue.key, { due_date: d }, { due_date: d });
  function setParent(key) {
    const p = parentOptions.find((o) => o.id === key);
    editIssue(issue.key, { parent: key }, { parent: key ? { id: p?.issueId ?? '', key, summary: p?.label ?? '' } : null });
  }

  // Parent candidates: issues of a higher-level type in this project.
  async function loadParents(q = '') {
    const level = meta.types.find((t) => t.id === issue.type.id)?.level ?? 0;
    const higher = meta.types.filter((t) => t.level > level).map((t) => t.id);
    if (!higher.length) return (parentOptions = []);
    const params = new URLSearchParams({ type: higher.join(','), limit: '50', order: 'updated' });
    if (q) params.set('q', q);
    const page = await api.get(`/projects/${encodeURIComponent(meta.key)}/issues?${params}`).catch(() => ({ items: [] }));
    parentOptions = [
      { id: null, label: 'No parent', icon: 'x' },
      ...page.items.filter((i) => i.id !== issue.id).map((i) => ({ id: i.key, issueId: i.id, label: i.summary, hint: i.key, icon: i.type.icon, iconColor: i.type.color, keywords: i.key })),
    ];
  }
  let parentQuery = '';
  let parentTimer;
  function onParentQuery(q) {
    if (q === parentQuery) return;
    parentQuery = q;
    clearTimeout(parentTimer);
    parentTimer = setTimeout(() => loadParents(q), 180);
  }

  const status = $derived(issue.status);
  const knownLabels = $derived([...new Set([...issueStore.knownLabels(), ...issue.labels])]);
</script>

{#snippet row(name, field, body)}
  <div class="row" class:flash={flashed.has(field)}>
    <dt>{name}</dt>
    <dd>{@render body()}</dd>
  </div>
{/snippet}

<dl class="fields">
  {#snippet statusBody()}
    <PickButton bind:this={pickers.status} label="Status" items={statusItems(meta.targets(status.id))} value={status.id} disabled={!canEdit} onselect={setStatus}>
      <Lozenge category={status.category} dotColor={status.color}>{status.name}</Lozenge>
    </PickButton>
  {/snippet}
  {@render row('Status', 'status', statusBody)}

  {#snippet assigneeBody()}
    <div class="assignee">
      <PickButton bind:this={pickers.assignee} label="Assignee" items={assigneeItems(meta, session.user)} value={issue.assignee?.id ?? null} disabled={!canEdit} onopen={loadPeople} onselect={setAssignee}>
        {#if issue.assignee}<Avatar user={issue.assignee} size={22} decorative /><span class="name">{issue.assignee.display_name || issue.assignee.username}</span>{:else}<span class="none">Unassigned</span>{/if}
      </PickButton>
      {#if canEdit && issue.assignee?.id !== session.user?.id}
        <IconButton icon="user-plus" size="sm" label="Assign to me" shortcut="I" onclick={assignToMe} />
      {/if}
    </div>
  {/snippet}
  {@render row('Assignee', 'assignee', assigneeBody)}

  {#snippet reporterBody()}
    {#if issue.reporter}<span class="static"><Avatar user={issue.reporter} size={22} decorative />{issue.reporter.display_name || issue.reporter.username}</span>{:else}<span class="none static">Nobody</span>{/if}
  {/snippet}
  {@render row('Reporter', 'reporter', reporterBody)}

  {#snippet priorityBody()}
    <PickButton bind:this={pickers.priority} label="Priority" items={priorityItems()} value={issue.priority} disabled={!canEdit} onselect={setPriority}>
      <PriorityIcon priority={issue.priority} /><span>{priorityOf(issue.priority).label}</span>
    </PickButton>
  {/snippet}
  {@render row('Priority', 'priority', priorityBody)}

  {#snippet typeBody()}
    <PickButton bind:this={pickers.type} label="Type" items={typeItems(meta.types)} value={issue.type.id} disabled={!canEdit} onselect={setType}>
      <TypeIcon type={issue.type} tip={false} /><span>{issue.type.name}</span>
    </PickButton>
  {/snippet}
  {@render row('Type', 'type', typeBody)}

  {#snippet labelsBody()}
    <PickButton
      bind:this={pickers.labels}
      label="Labels"
      multi
      items={labelItems(knownLabels)}
      value={issue.labels}
      disabled={!canEdit}
      create={(t) => (validLabel(t) ? { id: t, label: t } : null)}
      placeholder="Find or add a label…"
      emptyText="Type to add a label"
      onselect={setLabels}
    >
      {#if issue.labels.length}
        <span class="labels">{#each issue.labels as l (l)}<span class="label">{l}</span>{/each}</span>
      {:else}<span class="none">None</span>{/if}
    </PickButton>
  {/snippet}
  {@render row('Labels', 'labels', labelsBody)}

  {#snippet estimateBody()}
    <span class="estimate">
      <input
        class="inline"
        type="text"
        inputmode="decimal"
        autocomplete="off"
        aria-label="Estimate in story points"
        aria-invalid={!!estimateError || undefined}
        aria-describedby={estimateError ? 'estimate-err' : undefined}
        placeholder="None"
        value={issue.estimate ?? ''}
        style:--chars={issue.estimate == null ? 5 : Math.max(2, String(issue.estimate).length + 1)}
        disabled={!canEdit}
        onblur={(e) => setEstimate(e.currentTarget)}
        onkeydown={onEstimateKey}
      />
      {#if issue.estimate !== null && !estimateError}<span class="unit" aria-hidden="true">{issue.estimate === 1 ? 'point' : 'points'}</span>{/if}
    </span>
    {#if estimateError}<p class="field-error" id="estimate-err" role="alert">{estimateError}</p>{/if}
  {/snippet}
  {@render row('Estimate', 'estimate', estimateBody)}

  {#snippet dueBody()}
    <DatePicker bind:this={pickers.due} label="Due date" value={issue.due_date} done={issue.status.category === 'done'} disabled={!canEdit} onselect={setDue} />
  {/snippet}
  {@render row('Due date', 'due_date', dueBody)}

  {#snippet parentBody()}
    <div class="parent">
      <PickButton
        bind:this={pickers.parent}
        label="Parent"
        items={parentOptions}
        value={issue.parent?.key ?? null}
        disabled={!canEdit}
        placeholder="Search epics and stories…"
        emptyText="No issue can be its parent"
        onopen={() => loadParents()}
        onquery={onParentQuery}
        localFilter={false}
        onselect={setParent}
        width={340}
      >
        {#if issue.parent}<Icon name="layers" size={15} /><span class="mono">{issue.parent.key}</span>{:else}<span class="none">None</span>{/if}
      </PickButton>
      {#if issue.parent}<a class="parent-link" href="/issues/{encodeURIComponent(issue.parent.key)}">{issue.parent.summary}</a>{/if}
    </div>
  {/snippet}
  {@render row('Parent', 'parent', parentBody)}

  {#snippet watchersBody()}
    <Watchers {issue} {meta} rev={watchersRev} />
  {/snippet}
  {@render row('Watchers', 'watchers', watchersBody)}
</dl>

<dl class="dates">
  <div><dt>Created</dt><dd title={formatDateTime(issue.created_at)}>{relativeTime(issue.created_at)}</dd></div>
  <div><dt>Updated</dt><dd title={formatDateTime(issue.updated_at)}>{relativeTime(issue.updated_at)}</dd></div>
  {#if issue.resolved_at}<div><dt>Resolved</dt><dd title={formatDateTime(issue.resolved_at)}>{formatDate(issue.resolved_at)}</dd></div>{/if}
</dl>

<style>
  .fields {
    display: grid;
    gap: 2px;
    margin: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 92px minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2);
    min-height: 36px;
    border-radius: var(--radius-sm);
  }
  .row.flash {
    animation: patina 2.4s var(--ease-out);
  }
  @keyframes patina {
    0%,
    30% {
      background: var(--accent-soft);
    }
  }
  dt {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0;
    min-width: 0;
    font-size: var(--text-md);
  }
  .estimate {
    display: inline-flex;
    align-items: baseline;
    gap: var(--space-1);
  }
  .estimate .inline {
    width: calc(var(--chars, 4) * 1ch + 2 * var(--space-2));
    max-width: 12ch;
  }
  .unit {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .field-error {
    color: var(--danger);
    font-size: var(--text-xs);
  }
  .assignee :global(.pick) {
    flex: 1;
  }
  .assignee,
  .parent {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }
  .parent {
    flex-wrap: wrap;
    row-gap: 0;
  }
  .parent-link {
    flex-basis: 100%;
    font-size: var(--text-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .none {
    color: var(--text-faint);
  }
  .static {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
  }
  .labels {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .label {
    padding: 1px var(--space-2);
    border-radius: var(--radius-xs);
    background: var(--neutral-soft);
    color: var(--neutral-soft-text);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
  .inline {
    height: 32px;
    padding: 0 var(--space-2);
    margin-left: calc(-1 * var(--space-2));
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    max-width: 160px;
  }
  .inline:not(:disabled):hover {
    background: var(--surface-3);
  }
  .inline:focus-visible {
    outline: none;
    border-color: var(--accent);
    background: var(--surface);
  }
  .dates {
    display: grid;
    gap: var(--space-1);
    margin: var(--space-4) 0 0;
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
  }
  .dates div {
    display: grid;
    grid-template-columns: 92px 1fr;
    gap: var(--space-2);
  }
  .dates dt,
  .dates dd {
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
</style>
