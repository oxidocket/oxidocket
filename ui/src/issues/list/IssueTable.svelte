<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The issue list: an ARIA grid that renders only the rows near the
  // viewport (fixed row height), so thousands of issues scroll smoothly.
  // Keyboard: j/k or arrows move, Enter opens, x selects (shift extends).
  // Status, priority and assignee edit in place through one shared picker.
  import Avatar from '../../components/Avatar.svelte';
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Spinner from '../../components/Spinner.svelte';
  import Button from '../../components/Button.svelte';
  import Picker from '../Picker.svelte';
  import TypeIcon from '../TypeIcon.svelte';
  import PriorityIcon from '../PriorityIcon.svelte';
  import { statusItems, priorityItems, labelItems, validLabel } from '../pickerItems.js';
  import { assigneeItems, loadPeople } from '../../state/people.svelte.js';
  import { issueStore } from '../../state/issues.svelte.js';
  import { session } from '../../state/session.svelte.js';
  import { relativeTime } from '../../lib/format.js';
  import { fieldsPhrase } from '../../lib/activityText.js';
  import { setField } from '../actions.js';

  const ROW = 42;
  const OVERSCAN = 12;

  /**
   * @type {{ items: any[], meta: any, highlights: Map<string, any>, outOfFilter: Set<string>,
   *          selected?: Set<string>, activeId?: string|null, openKey?: string|null, hasMore?: boolean, loadingMore?: boolean,
   *          onloadmore?: () => void, onopen: (key: string) => void, label: string, selectable?: boolean }}
   * `selectable: false` for lists with nothing to do with a selection (search across projects).
   */
  let {
    items,
    meta,
    highlights,
    outOfFilter,
    selected = $bindable(new Set()),
    activeId = $bindable(null),
    openKey = null,
    hasMore = false,
    loadingMore = false,
    onloadmore,
    onopen,
    label,
    selectable = true,
  } = $props();

  /** @type {HTMLElement} */ let grid = $state();
  let top = $state(0);
  let viewH = $state(800);
  let scrollY = $state(0);
  // The keyboard cursor follows an issue, not a position, so live inserts
  // and reorders never move it onto a different issue.
  let anchorId = null;
  let lastIndex = 0;
  // Until you first move or click, the cursor rests on the first row without
  // being "used": the first j lands on row 1 instead of skipping it.
  let engaged = $state(false);

  const canEdit = $derived(meta.canEdit);
  const start = $derived(Math.max(0, Math.floor((scrollY - top) / ROW) - OVERSCAN));
  const end = $derived(Math.min(items.length, Math.ceil((scrollY + viewH - top) / ROW) + OVERSCAN));
  const rows = $derived(items.slice(start, end));
  const active = $derived.by(() => {
    const i = items.findIndex((x) => x.id === activeId);
    return i >= 0 ? i : Math.max(0, Math.min(lastIndex, items.length - 1));
  });
  const activeIssue = $derived(items[active]);
  function setActive(i) {
    lastIndex = i;
    activeId = items[i]?.id ?? null;
  }

  function measure() {
    if (!grid) return;
    top = grid.getBoundingClientRect().top + window.scrollY;
    viewH = window.innerHeight;
    scrollY = window.scrollY;
  }
  $effect(() => {
    measure();
    let frame = 0;
    const onScroll = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        scrollY = window.scrollY;
      });
    };
    const ro = new ResizeObserver(measure);
    ro.observe(document.body);
    window.addEventListener('scroll', onScroll, { passive: true });
    window.addEventListener('resize', measure);
    return () => {
      cancelAnimationFrame(frame);
      ro.disconnect();
      window.removeEventListener('scroll', onScroll);
      window.removeEventListener('resize', measure);
    };
  });

  // Infinite scroll: fetch the next page as the end comes into view.
  $effect(() => {
    if (hasMore && !loadingMore && end >= items.length - 15 && items.length) onloadmore?.();
  });

  $effect(() => {
    // The active issue left the list: the cursor stays at its position.
    if (activeIssue && activeIssue.id !== activeId) activeId = activeIssue.id;
    lastIndex = active;
  });

  /** Keep row `i` on screen (below the sticky top bar). */
  function reveal(i) {
    const rowTop = top + i * ROW;
    const minY = rowTop - 140;
    const maxY = rowTop + ROW + 80 - window.innerHeight;
    if (window.scrollY > minY) window.scrollTo({ top: Math.max(0, minY) });
    else if (window.scrollY < maxY) window.scrollTo({ top: maxY });
  }

  export function move(delta) {
    if (!items.length) return;
    const i = engaged ? Math.max(0, Math.min(items.length - 1, active + delta)) : active;
    engaged = true;
    setActive(i);
    reveal(i);
    return items[i];
  }

  /** Put the cursor on an issue (the one opened from a link or the palette). */
  export function cursorTo(id) {
    const i = items.findIndex((x) => x.id === id);
    if (i < 0) return;
    setActive(i);
    engaged = true;
    reveal(i);
  }

  export function focus() {
    grid?.focus({ preventScroll: true });
  }

  export function toggleSelect(i = active, { range = false } = {}) {
    if (!selectable) return;
    const issue = items[i];
    if (!issue) return;
    engaged = true;
    const next = new Set(selected);
    if (range) {
      const anchor = Math.max(0, items.findIndex((x) => x.id === anchorId));
      const [a, b] = [Math.min(anchor, i), Math.max(anchor, i)];
      const on = !selected.has(issue.id);
      for (let k = a; k <= b; k++) on ? next.add(items[k].id) : next.delete(items[k].id);
    } else {
      next.has(issue.id) ? next.delete(issue.id) : next.add(issue.id);
      anchorId = issue.id;
    }
    selected = next;
  }

  /** Shift+X: select every row from the last one you selected to the cursor. */
  export function extendSelect() {
    if (!selectable) return;
    const issue = items[active];
    if (!issue) return;
    engaged = true;
    const anchor = items.findIndex((x) => x.id === anchorId);
    const next = new Set(selected);
    const [a, b] = anchor < 0 ? [active, active] : [Math.min(anchor, active), Math.max(anchor, active)];
    for (let k = a; k <= b; k++) next.add(items[k].id);
    selected = next;
  }

  /** Select every loaded issue, or clear if they all are. */
  export function selectAll() {
    if (!selectable) return;
    selected = items.length && items.every((i) => selected.has(i.id)) ? new Set() : new Set(items.map((i) => i.id));
  }

  // ---- the shared inline picker
  let picker = $state({ open: false, field: '', anchor: null, issue: null });
  const pickerItems = $derived.by(() => {
    const { field, issue } = picker;
    if (!issue) return [];
    if (field === 'status') return statusItems(meta.targets(issue.status.id));
    if (field === 'priority') return priorityItems();
    if (field === 'assignee') return assigneeItems(meta, session.user);
    if (field === 'labels') return labelItems([...new Set([...issueStore.knownLabels(), ...issue.labels])]);
    return [];
  });
  const pickerValue = $derived(
    picker.field === 'status' ? picker.issue?.status.id : picker.field === 'priority' ? picker.issue?.priority : picker.field === 'labels' ? picker.issue?.labels : (picker.issue?.assignee?.id ?? null),
  );

  function openPicker(field, issue, anchor) {
    if (!canEdit || !anchor) return;
    if (field === 'assignee') loadPeople();
    picker = { open: true, field, issue, anchor };
  }

  /** Open a field picker on the active row (shortcuts s, a, p, l). */
  export function editActive(field) {
    const issue = activeIssue;
    if (!issue) return;
    reveal(active);
    requestAnimationFrame(() => {
      const row = grid?.querySelector(`[data-id="${issue.id}"]`);
      openPicker(field, issue, row?.querySelector(`[data-field="${field === 'labels' ? 'summary' : field}"]`));
    });
  }

  function onGridKey(e) {
    if (e.target !== grid || e.altKey || e.metaKey || e.ctrlKey) return;
    if (e.key === 'ArrowDown') move(1);
    else if (e.key === 'ArrowUp') move(-1);
    else if (e.key === 'Home') move(-items.length);
    else if (e.key === 'End') move(items.length);
    else if (e.key === 'PageDown') move(Math.floor(window.innerHeight / ROW) - 2);
    else if (e.key === 'PageUp') move(-(Math.floor(window.innerHeight / ROW) - 2));
    else if (e.key === 'Enter' && activeIssue) onopen(activeIssue.key);
    else if (e.key === ' ' && activeIssue) toggleSelect(active, { range: e.shiftKey });
    else return;
    e.preventDefault();
  }

  function onRowClick(e, i, issue) {
    setActive(i);
    engaged = true;
    if (e.target.closest('button, input, a[data-native]')) return;
    if (e.shiftKey) return toggleSelect(i, { range: true });
    if (e.metaKey || e.ctrlKey) {
      // On the key link the browser opens the tab itself.
      if (!e.target.closest('a')) window.open(`/issues/${encodeURIComponent(issue.key)}`, '_blank', 'noopener');
      return;
    }
    e.preventDefault();
    onopen(issue.key);
  }

  const who = (id) => {
    const u = meta.user(id);
    return u ? u.display_name || u.username : 'Someone';
  };
</script>

<div
  bind:this={grid}
  class="grid"
  role="grid"
  tabindex="0"
  aria-label={label}
  aria-rowcount={hasMore ? -1 : items.length + 1}
  aria-colcount="8"
  aria-multiselectable={selectable}
  aria-activedescendant={engaged && activeIssue && active >= start && active < end ? `row-${activeIssue.id}` : undefined}
  onkeydown={onGridKey}
>
  <div class="row head" role="row" aria-rowindex="1">
    <span role="columnheader" class="c-select"><span class="visually-hidden">Selected</span></span>
    <span role="columnheader" class="c-type"><span class="visually-hidden">Type</span></span>
    <span role="columnheader" class="c-key">Key</span>
    <span role="columnheader" class="c-summary">Summary</span>
    <span role="columnheader" class="c-status">Status</span>
    <span role="columnheader" class="c-prio"><span class="visually-hidden">Priority</span><Icon name="priority-high" size={14} /></span>
    <span role="columnheader" class="c-who"><span class="visually-hidden">Assignee</span><Icon name="user" size={14} /></span>
    <span role="columnheader" class="c-when">Updated</span>
  </div>

  <div class="body" style:height="{items.length * ROW}px">
    <div class="window" style:transform="translateY({start * ROW}px)">
      {#each rows as issue, j (issue.id)}
        {@const i = start + j}
        {@const h = highlights.get(issue.id)}
        <div
          id="row-{issue.id}"
          data-id={issue.id}
          class="row"
          class:active={engaged && i === active}
          class:open={issue.key === openKey}
          class:selected={selected.has(issue.id)}
          class:stale={outOfFilter.has(issue.id)}
          class:live={!!h}
          role="row"
          tabindex="-1"
          aria-rowindex={i + 2}
          aria-selected={selectable ? selected.has(issue.id) : undefined}
          title={outOfFilter.has(issue.id) ? 'No longer matches the filters; it leaves the list when you refresh.' : undefined}
          onclick={(e) => onRowClick(e, i, issue)}
          onkeydown={() => {}}
        >
          <span role="gridcell" class="c-select">
            {#if selectable}<input type="checkbox" tabindex="-1" checked={selected.has(issue.id)} aria-label="Select {issue.key}" onclick={(e) => (e.stopPropagation(), setActive(i), toggleSelect(i, { range: e.shiftKey }))} />{/if}
          </span>
          <span role="gridcell" class="c-type"><TypeIcon type={issue.type} size={16} /></span>
          <span role="gridcell" class="c-key"><a href="/issues/{encodeURIComponent(issue.key)}" tabindex="-1" class="mono">{issue.key}</a></span>
          <span role="gridcell" class="c-summary" data-field="summary">
            <span class="summary" class:done={issue.status.category === 'done'}>{issue.summary}</span>
            {#if issue.labels.length}
              <span class="labels">{#each issue.labels.slice(0, 3) as l (l)}<span class="label">{l}</span>{/each}{#if issue.labels.length > 3}<span class="label more">+{issue.labels.length - 3}</span>{/if}</span>
            {/if}
          </span>
          <span role="gridcell" class="c-status">
            <button type="button" tabindex="-1" data-field="status" class="cell-btn" disabled={!canEdit} aria-label="Status: {issue.status.name}. Change" onclick={(e) => openPicker('status', issue, e.currentTarget)}>
              <Lozenge category={issue.status.category} dotColor={issue.status.color}>{issue.status.name}</Lozenge>
            </button>
          </span>
          <span role="gridcell" class="c-prio">
            <button type="button" tabindex="-1" data-field="priority" class="cell-btn" disabled={!canEdit} aria-label="Priority. Change" onclick={(e) => openPicker('priority', issue, e.currentTarget)}>
              <PriorityIcon priority={issue.priority} />
            </button>
          </span>
          <span role="gridcell" class="c-who">
            <button
              type="button"
              tabindex="-1"
              data-field="assignee"
              class="cell-btn"
              disabled={!canEdit}
              aria-label="Assignee: {issue.assignee ? issue.assignee.display_name || issue.assignee.username : 'unassigned'}. Change"
              onclick={(e) => openPicker('assignee', issue, e.currentTarget)}
            >
              {#if issue.assignee}<Avatar user={issue.assignee} size={24} decorative />{:else}<span class="nobody"><Icon name="user" size={13} /></span>{/if}
            </button>
          </span>
          <span role="gridcell" class="c-when">
            {#if h}
              <span class="by" title="{who(h.actorId)} {h.kind === 'issue.created' ? 'created this' : `changed ${fieldsPhrase(h.fields)}`}">
                {#if meta.user(h.actorId)}<Avatar user={meta.user(h.actorId)} size={18} decorative />{/if}
                <span>{h.kind === 'issue.created' ? 'new' : 'now'}</span>
              </span>
            {:else}
              <time datetime={issue.updated_at}>{relativeTime(issue.updated_at)}</time>
            {/if}
          </span>
        </div>
      {/each}
    </div>
  </div>
</div>

{#if hasMore}
  <div class="load-more">
    {#if loadingMore}<Spinner label="Loading more issues" />{:else}<Button size="sm" variant="ghost" onclick={() => onloadmore?.()}>Load more issues</Button>{/if}
  </div>
{/if}

<Picker
  bind:open={picker.open}
  anchor={picker.anchor}
  label="Change {picker.field} of {picker.issue?.key}"
  items={pickerItems}
  value={pickerValue}
  multi={picker.field === 'labels'}
  create={picker.field === 'labels' ? (t) => (validLabel(t) ? { id: t, label: t } : null) : undefined}
  onselect={(v) => setField(meta, picker.issue, picker.field, v)}
  onclose={() => queueMicrotask(focus)}
/>

<style>
  .grid {
    container-type: inline-size;
    --cols: 30px 22px 76px minmax(0, 1fr) 132px 32px 34px 70px;
    position: relative;
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
    box-shadow: var(--hairline-highlight);
  }
  /* The active row carries the keyboard cursor; the grid itself only tints its edge. */
  .grid:focus-visible {
    outline: none;
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  }
  .row {
    display: grid;
    grid-template-columns: var(--cols);
    align-items: center;
    gap: var(--space-2);
    height: 42px;
    padding: 0 var(--space-3) 0 var(--space-2);
    border-bottom: 1px solid var(--border);
    position: relative;
  }
  .head {
    position: sticky;
    top: var(--topbar-height);
    z-index: 2;
    height: 34px;
    background: var(--surface-2);
    border-radius: var(--radius-lg) var(--radius-lg) 0 0;
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
  }
  .body {
    position: relative;
  }
  .window {
    will-change: transform;
  }
  .body .row {
    cursor: pointer;
  }
  .body .row:hover {
    background: var(--surface-2);
  }
  .row.selected {
    background: color-mix(in srgb, var(--accent-soft) 60%, transparent);
  }
  .row.open {
    background: var(--surface-3);
  }
  /* The keyboard cursor: a patina bar on the left edge, shown while the grid has focus. */
  .grid:focus-visible .row.active,
  .grid:focus-within .row.active {
    box-shadow: inset 3px 0 0 var(--accent);
    background: var(--surface-2);
  }
  .row.stale {
    opacity: 0.55;
  }
/* Someone else just changed this row: a patina wash sweeps across behind it, then fades. */
.body .row.live {
  background-image: linear-gradient(90deg, var(--accent-soft) 0%, var(--accent-soft) 45%, transparent 100%);
  background-repeat: no-repeat;
  background-size: 220% 100%;
  animation: oxidise 3.6s var(--ease-out) forwards;
}
@keyframes oxidise {
  0% {
    background-position: 100% 0;
  }
  18% {
    background-position: 0 0;
    background-size: 220% 100%;
  }
  100% {
    background-position: 0 0;
    background-size: 0% 100%;
  }
}
  .c-select {
    display: grid;
    place-items: center;
  }
  .c-select input {
    width: 15px;
    height: 15px;
    margin: 0;
    accent-color: var(--accent-solid);
    cursor: pointer;
  }
  .c-type {
    display: grid;
    place-items: center;
  }
  .c-key a {
    color: var(--text-muted);
    text-decoration: none;
    white-space: nowrap;
  }
  .row:hover .c-key a {
    color: var(--text);
  }
  .c-summary {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }
  .summary {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: var(--weight-medium);
  }
  .summary.done {
    color: var(--text-muted);
    font-weight: var(--weight-regular);
  }
  .labels {
    display: inline-flex;
    gap: var(--space-1);
    flex: none;
  }
  .label {
    padding: 0 var(--space-1-5);
    border-radius: var(--radius-xs);
    border: 1px solid var(--border-strong);
    color: var(--text-muted);
    font-size: 11px;
    line-height: 18px;
  }
  .cell-btn {
    display: inline-grid;
    place-items: center;
    max-width: 100%;
    padding: 2px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .cell-btn:disabled {
    cursor: inherit;
  }
  .cell-btn:not(:disabled):hover {
    background: var(--surface-3);
  }
  .c-status .cell-btn {
    justify-items: start;
  }
  .c-status :global(.lozenge) {
    max-width: 124px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .nobody {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 50%;
    border: 1px dashed var(--control-border);
    color: var(--text-faint);
  }
  .c-when {
    font-size: var(--text-xs);
    color: var(--text-muted);
    text-align: right;
    white-space: nowrap;
  }
  .by {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--accent-soft-text);
    font-weight: var(--weight-semibold);
  }
  .c-prio,
  .c-who {
    display: grid;
    place-items: center;
  }
  .load-more {
    display: grid;
    place-items: center;
    padding: var(--space-4);
  }
  @container (max-width: 760px) {
    .row {
      grid-template-columns: 26px 20px 70px minmax(0, 1fr) 112px 30px 30px;
    }
    .c-when,
    .labels {
      display: none;
    }
  }
  @container (max-width: 520px) {
    .row {
      grid-template-columns: 20px 64px minmax(0, 1fr) 96px 30px;
    }
    .c-select,
    .c-prio {
      display: none;
    }
  }
</style>
