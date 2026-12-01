<script>
  // Workflow transitions: either any status may move to any other, or only
  // the moves ticked in a from → to matrix (one list per status on narrow
  // screens). Changes are a draft until saved. Rules in lib/workflow.js.
  import Button from '../../components/Button.svelte';
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Switch from '../../components/Switch.svelte';
  import { api } from '../../lib/api.js';
  import { allPairs, isAllowed, sameWorkflow, toggleTransition, workflowBody, workflowIssues } from '../../lib/workflow.js';
  import { failToast } from '../../state/issues.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ meta: any }} */
  let { meta } = $props();

  const saved = $derived({ restricted: !!meta.restricted, transitions: meta.transitions ?? [] });
  /** @type {{ restricted: boolean, transitions: any[] } | null} */
  let draft = $state.raw(null);
  const view = $derived(draft ?? saved);
  const dirty = $derived(!!draft && !sameWorkflow(draft, saved));
  const notes = $derived(workflowIssues(meta.statuses, view));
  const locked = $derived(!!meta.project?.is_archived);
  let busy = $state(false);

  function setAnyToAny(any) {
    // Restricting starts from every move allowed, so nothing is blocked
    // until you untick it.
    const transitions = view.transitions.length ? view.transitions : allPairs(meta.statuses);
    draft = { restricted: !any, transitions };
  }
  const toggle = (from, to) => (draft = { ...view, transitions: toggleTransition(view.transitions, from, to) });

  async function save() {
    busy = true;
    try {
      await api.put(`/projects/${encodeURIComponent(meta.key)}/workflow/transitions`, workflowBody(draft));
      await meta.reloadWorkflow();
      draft = null;
      toast.success('Workflow saved');
    } catch (e) {
      failToast('', e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="panel card" aria-labelledby="wf-h">
  <h2 id="wf-h">Workflow</h2>
  <p class="lede">Which status an issue can move to next. Moves that aren’t allowed are refused, on boards and in the issue view alike.</p>

  <Switch checked={!view.restricted} disabled={locked || busy} onchange={setAnyToAny}>Any status can move to any other</Switch>

  {#if view.restricted}
    <div class="matrix-wrap">
      <table class="matrix">
        <caption>Allowed moves: from the status in each row to the status in each column.</caption>
        <thead>
          <tr>
            <th scope="col"><span class="visually-hidden">From</span><span aria-hidden="true">From ↓ · To →</span></th>
            {#each meta.statuses as to (to.id)}<th scope="col"><Lozenge category={to.category} dotColor={to.color}>{to.name}</Lozenge></th>{/each}
          </tr>
        </thead>
        <tbody>
          {#each meta.statuses as from (from.id)}
            <tr>
              <th scope="row"><Lozenge category={from.category} dotColor={from.color}>{from.name}</Lozenge></th>
              {#each meta.statuses as to (to.id)}
                <td>
                  {#if from.id === to.id}
                    <span class="self" aria-hidden="true">—</span>
                  {:else}
                    <input type="checkbox" aria-label="{from.name} to {to.name}" checked={isAllowed(view.transitions, from.id, to.id)} disabled={locked || busy} onchange={() => toggle(from.id, to.id)} />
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
        <fieldset>
          <legend>From <Lozenge category={from.category} dotColor={from.color}>{from.name}</Lozenge> to</legend>
          {#each meta.statuses.filter((s) => s.id !== from.id) as to (to.id)}
            <label class="move">
              <input type="checkbox" checked={isAllowed(view.transitions, from.id, to.id)} disabled={locked || busy} onchange={() => toggle(from.id, to.id)} />
              {to.name}
            </label>
          {/each}
        </fieldset>
      {/each}
    </div>
  {/if}

  {#if notes.length}
    <ul class="notes">
      {#each notes as n (n)}<li><Icon name="alert" size={14} />{n}</li>{/each}
    </ul>
  {/if}

  {#if !locked}
    <div class="actions">
      {#if dirty}<span class="unsaved" role="status">Unsaved changes</span>{/if}
      <Button variant="ghost" disabled={!dirty || busy} onclick={() => (draft = null)}>Reset</Button>
      <Button variant="primary" loading={busy} disabled={!dirty} onclick={save}>Save workflow</Button>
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
  .self {
    color: var(--text-subtle, var(--text-muted));
  }
  .by-status {
    display: none;
    gap: var(--space-3);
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
