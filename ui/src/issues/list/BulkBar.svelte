<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Actions for the selected issues: one all-or-nothing bulk update.
  import Icon from '../../components/Icon.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import PickButton from '../PickButton.svelte';
  import { statusItems, priorityItems, labelItems, validLabel, typeItems } from '../pickerItems.js';
  import { assigneeItems, ensureAssignable, loadPeople } from '../../state/people.svelte.js';
  import { bulkEdit, issueStore } from '../../state/issues.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { changeFor } from '../actions.js';

  /** @type {{ keys: string[], meta: any, onclear: () => void }} */
  let { keys, meta, onclear } = $props();

  let busy = $state(false);
  /** @type {Record<string, any>} */ const pickers = $state({});

  /** Open a field picker for the whole selection (shortcuts s, a, p, l). */
  export function show(field) {
    if (field === 'assignee') loadPeople();
    pickers[field]?.show();
  }

  async function apply(field, value) {
    if (busy) return;
    if (field === 'assignee' && !(await ensureAssignable(meta, value))) return;
    const c = changeFor(meta, field, value);
    if (!c) return;
    busy = true;
    await bulkEdit(meta.key, keys, c.changes, c.optimistic);
    busy = false;
  }

  async function addLabels(labels) {
    if (!labels.length || busy) return;
    busy = true;
    await bulkEdit(meta.key, keys, { add_labels: labels });
    busy = false;
  }
</script>

<div class="bulk" role="toolbar" aria-label="Bulk actions for {keys.length} selected issues">
  <span class="count" aria-live="polite"><strong>{keys.length}</strong> selected</span>
  <span class="sep" aria-hidden="true"></span>
  <PickButton bind:this={pickers.status} variant="button" label="Set status of selected" items={statusItems(meta.statuses)} disabled={busy} onselect={(v) => apply('status', v)}>
    <Icon name="layers" size={15} />Status
  </PickButton>
  <PickButton bind:this={pickers.assignee} variant="button" label="Assign selected" items={assigneeItems(meta, session.user)} disabled={busy} onopen={loadPeople} onselect={(v) => apply('assignee', v)}>
    <Icon name="user" size={15} />Assignee
  </PickButton>
  <PickButton bind:this={pickers.priority} variant="button" label="Set priority of selected" items={priorityItems()} disabled={busy} onselect={(v) => apply('priority', v)}>
    <Icon name="priority-high" size={15} />Priority
  </PickButton>
  <PickButton variant="button" label="Set type of selected" items={typeItems(meta.types)} disabled={busy} onselect={(v) => apply('type', v)}>
    <Icon name="ticket" size={15} />Type
  </PickButton>
  <PickButton
    bind:this={pickers.labels}
    variant="button"
    label="Add labels to selected"
    multi
    items={labelItems(issueStore.knownLabels())}
    value={[]}
    create={(t) => (validLabel(t) ? { id: t, label: t } : null)}
    emptyText="Type to add a label"
    disabled={busy}
    onselect={addLabels}
  >
    <Icon name="tag" size={15} />Add labels
  </PickButton>
  <IconButton icon="x" label="Clear selection" shortcut="Esc" size="sm" onclick={onclear} />
</div>

<style>
  .bulk {
    position: fixed;
    /* Centred in the space left of an open issue panel (see Project.svelte). */
    left: calc((100vw - var(--bulk-offset, 0px)) / 2);
    bottom: var(--space-6);
    width: max-content;
    z-index: var(--z-topbar);
    translate: -50% 0;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    justify-content: center;
    gap: var(--space-2);
    max-width: calc(100vw - var(--space-8));
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    background: var(--overlay);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
    animation: rise var(--dur-3) var(--ease-spring);
  }
  @keyframes rise {
    from {
      opacity: 0;
      translate: -50% 12px;
    }
  }
  .count {
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .count strong {
    font-variant-numeric: tabular-nums;
  }
  .sep {
    width: 1px;
    height: 20px;
    background: var(--border-strong);
  }
</style>
