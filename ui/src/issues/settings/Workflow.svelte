<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Workflow transitions: either any status may move to any other, or only
  // the moves ticked in a from → to matrix (one list per status on narrow
  // screens). Admins edit a draft and save it (over the version they saw:
  // another admin's save in between is a conflict, not overwritten); others
  // see it read-only, to know why a move is refused. Rules in lib/workflow.js.
  import { tick } from 'svelte';
  import Button from '../../components/Button.svelte';
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Switch from '../../components/Switch.svelte';
  import { api, ApiError } from '../../lib/api.js';
  import { allPairs, gridMove, isAllowed, sameWorkflow, toggleTransition, workflowBody, workflowIssues } from '../../lib/workflow.js';
  import { guardUnsaved } from '../../state/leaveGuard.js';
  import { failToast } from '../../state/issues.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ meta: any, readonly?: boolean }} */
  let { meta, readonly = false } = $props();

  const saved = $derived({ restricted: !!meta.restricted, transitions: meta.transitions ?? [] });
  // The draft remembers the version it started from: live updates refresh
  // `meta`, and saving over a newer version must be a conflict, not a
  // silent overwrite.
  /** @type {{ restricted: boolean, transitions: any[], base: string|null } | null} */
  let draft = $state.raw(null);
  const edit = (w) => (draft = { ...w, base: draft?.base ?? meta.workflowVersion ?? null });
  const view = $derived(draft ?? saved);
  const dirty = $derived(!!draft && !sameWorkflow(draft, saved));
  const notes = $derived(workflowIssues(meta.statuses, view));
  const locked = $derived(readonly || !!meta.project?.is_archived);
  let busy = $state(false);
  // The workflow or its statuses changed while this draft was open (seen
  // live, or on save).
  let refused = $state(false);
  const conflict = $derived(refused || (dirty && !!draft?.base && !!meta.workflowVersion && draft.base !== meta.workflowVersion));

  $effect(() => {
    if (dirty) return guardUnsaved('Your workflow changes are not saved yet.');
  });

  function setAnyToAny(any) {
    // Restricting starts from every move allowed, so nothing is blocked
    // until you untick it.
    const transitions = view.transitions.length ? view.transitions : allPairs(meta.statuses);
    edit({ restricted: !any, transitions });
  }
  const toggle = (from, to) => edit({ restricted: view.restricted, transitions: toggleTransition(view.transitions, from, to) });

  async function save() {
    busy = true;
    try {
      const headers = draft.base ? { 'If-Match': `"${draft.base}"` } : undefined;
      await api.put(`/projects/${encodeURIComponent(meta.key)}/workflow/transitions`, workflowBody(draft), { headers });
      await meta.reloadWorkflow();
      draft = null;
      refused = false;
      toast.success('Workflow saved');
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) refused = true;
      else failToast('', e);
    } finally {
      busy = false;
    }
  }
  async function takeTheirs() {
    await meta.reloadWorkflow();
    draft = null;
    refused = false;
  }

  // The matrix is one Tab stop; arrows move between its checkboxes.
  let active = $state([0, 1]);
  /** @type {HTMLTableElement} */ let table = $state();
  async function onGridKey(e) {
    const next = gridMove(meta.statuses.length, active, e.key);
    if (!next) return;
    e.preventDefault();
    active = next;
    await tick();
    table?.querySelector(`[data-cell="${next[0]}:${next[1]}"]`)?.focus();
  }
</script>

<section class="panel card" aria-labelledby="wf-h">
  <h2 id="wf-h">Workflow</h2>
  <p class="lede">
    Which status an issue can move to next. Moves that aren’t allowed are refused, on boards and in the issue view alike.
    {#if readonly}{' '}Only project admins can change it.{/if}
  </p>

  {#if readonly}
    <p class="mode"><Icon name={view.restricted ? 'lock' : 'check-circle'} size={16} />{view.restricted ? 'Only the moves below are allowed.' : 'Any status can move to any other.'}</p>
  {:else}
    <Switch checked={!view.restricted} disabled={locked || busy} onchange={setAnyToAny}>Any status can move to any other</Switch>
  {/if}

  {#if view.restricted}
    <div class="matrix-wrap">
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions (arrow keys move between the checkboxes inside) -->
      <table class="matrix" bind:this={table} onkeydown={readonly ? undefined : onGridKey}>
        <caption>Allowed moves: from the status in each row to the status in each column.{#if !readonly}{' '}Arrow keys move between them.{/if}</caption>
        <thead>
          <tr>
            <th scope="col"><span class="visually-hidden">From</span><span aria-hidden="true">From ↓ · To →</span></th>
            {#each meta.statuses as to (to.id)}<th scope="col"><Lozenge category={to.category} dotColor={to.color}>{to.name}</Lozenge></th>{/each}
          </tr>
        </thead>
        <tbody>
          {#each meta.statuses as from, r (from.id)}
            <tr>
              <th scope="row"><Lozenge category={from.category} dotColor={from.color}>{from.name}</Lozenge></th>
              {#each meta.statuses as to, c (to.id)}
                {@const allowed = isAllowed(view.transitions, from.id, to.id)}
                <td>
                  {#if from.id === to.id}
                    <span class="self" aria-hidden="true">—</span>
                  {:else if readonly}
                    <span class="mark" class:yes={allowed}><Icon name={allowed ? 'check' : 'x'} size={14} /><span class="visually-hidden">{from.name} to {to.name}: {allowed ? 'allowed' : 'not allowed'}</span></span>
                  {:else}
                    <input
                      type="checkbox"
                      data-cell="{r}:{c}"
                      tabindex={active[0] === r && active[1] === c ? 0 : -1}
                      aria-label="{from.name} to {to.name}"
                      checked={allowed}
                      disabled={locked || busy}
                      onfocus={() => (active = [r, c])}
                      onchange={() => toggle(from.id, to.id)}
                    />
                  {/if}
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>

    <div class="by-status">
      {#each meta.statuses as from (from.id)}
        {@const others = meta.statuses.filter((s) => s.id !== from.id)}
        {#if readonly}
          <p class="from-list">
            From <Lozenge category={from.category} dotColor={from.color}>{from.name}</Lozenge> to
            {others.filter((to) => isAllowed(view.transitions, from.id, to.id)).map((to) => to.name).join(', ') || 'nowhere'}
          </p>
        {:else}
          <fieldset>
            <legend>From <Lozenge category={from.category} dotColor={from.color}>{from.name}</Lozenge> to</legend>
            {#each others as to (to.id)}
              <label class="move">
                <input type="checkbox" checked={isAllowed(view.transitions, from.id, to.id)} disabled={locked || busy} onchange={() => toggle(from.id, to.id)} />
                {to.name}
              </label>
            {/each}
          </fieldset>
        {/if}
      {/each}
    </div>
  {/if}

  {#if notes.length && !readonly}
    <ul class="notes">
      {#each notes as n (n)}<li><Icon name="alert" size={14} />{n}</li>{/each}
    </ul>
  {/if}

  {#if conflict}
    <div class="conflict" role="alert">
      <Icon name="alert" size={16} />
      <p>The workflow or its statuses changed while you were editing, so your changes can’t be saved over it. Load the current version (your changes are dropped), then make yours again.</p>
      <Button size="sm" onclick={takeTheirs}>Load the current version</Button>
    </div>
  {/if}

  {#if !locked}
    <div class="actions">
      <span class="unsaved" role="status">{dirty ? 'Unsaved changes' : ''}</span>
      <Button variant="ghost" disabled={!dirty || busy} onclick={() => ((draft = null), (refused = false))}>Reset</Button>
      <Button variant="primary" loading={busy} disabled={!dirty || conflict} onclick={save}>Save workflow</Button>
    </div>
  {/if}
</section>

<style>
  section {
    display: grid;
    gap: var(--space-4);
  }
  .lede {
    margin: 0;
    color: var(--text-muted);
  }
  .mode {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0;
    font-weight: var(--weight-medium);
  }
  .matrix-wrap {
    overflow-x: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .matrix {
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  caption {
    padding: var(--space-2) var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-xs);
    text-align: left;
  }
  .matrix th,
  .matrix td {
    padding: var(--space-2) var(--space-3);
    border-top: 1px solid var(--border);
    text-align: center;
    white-space: nowrap;
  }
  .matrix th[scope='row'],
  .matrix thead th:first-child {
    text-align: left;
    color: var(--text-muted);
    font-weight: var(--weight-medium);
  }
  .matrix input,
  .move input {
    width: 16px;
    height: 16px;
    accent-color: var(--accent-solid);
  }
  .self,
  .mark {
    color: var(--text-muted);
  }
  .mark {
    display: inline-flex;
  }
  .mark.yes {
    color: var(--accent);
  }
  .by-status {
    display: none;
    gap: var(--space-3);
  }
  .from-list {
    margin: 0;
    font-size: var(--text-sm);
  }
  fieldset {
    display: grid;
    gap: var(--space-1-5);
    margin: 0;
    padding: var(--space-2) var(--space-3) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  legend {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: 0 var(--space-1);
    font-size: var(--text-sm);
  }
  .move {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 32px;
    font-size: var(--text-sm);
  }
  .notes {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    color: var(--warn);
    font-size: var(--text-sm);
    list-style: none;
  }
  .notes li {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  .conflict {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--warn);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    font-size: var(--text-sm);
  }
  .conflict p {
    flex: 1 1 240px;
    margin: 0;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  .unsaved {
    margin-right: auto;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  @media (max-width: 640px) {
    .matrix-wrap {
      display: none;
    }
    .by-status {
      display: grid;
    }
  }
</style>
