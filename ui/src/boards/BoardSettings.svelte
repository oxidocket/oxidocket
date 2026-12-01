<script>
  // Board settings (project admins): name, swimlanes, ordering and done
  // cards; which issues the board shows (a filter, or an OQL query); sprint
  // rules for scrum boards; the columns; deleting the board.
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Select from '../components/Select.svelte';
  import Textarea from '../components/Textarea.svelte';
  import ColumnEditor from './ColumnEditor.svelte';
  import { api } from '../lib/api.js';
  import { boardHref } from './links.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { errorText, PRIORITIES } from '../state/issues.svelte.js';
  import { navigate, setLeaveGuard } from '../state/nav.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { ORDERINGS, ROLES, SWIMLANES } from './options.js';

  /** @type {{ board: any, meta: any, onchanged: () => void }} */
  let { board, meta, onchanged } = $props();

  const formOf = (b) => ({
    name: b.name,
    swimlanes: b.swimlanes,
    ordering: b.ordering,
    hideDone: b.hide_done_after_days ?? '',
    role: b.sprint_manager_role,
    parallel: b.allow_parallel_sprints,
    scope: b.filter_oql ? 'oql' : b.filter ? 'filter' : 'all',
    oql: b.filter_oql ?? '',
    types: b.filter?.type_ids ?? [],
    prios: b.filter?.priorities ?? [],
    labels: (b.filter?.labels ?? []).join(', '),
    people: b.filter?.assignee_ids ?? [],
    unassigned: !!b.filter?.unassigned,
    parents: b.filter?.parent_ids ?? null,
  });

  // Editing copies: they start from the board and are reset on save or discard.
  // svelte-ignore state_referenced_locally
  let saved = $state.raw(formOf(board));
  // svelte-ignore state_referenced_locally
  let form = $state(formOf(board));
  let busy = $state(false);
  let errors = $state.raw({});
  let columnsDirty = $state(false);
  let oqlPending = $state(false);

  const scrum = $derived(board.kind === 'scrum');
  const generalDirty = $derived(JSON.stringify($state.snapshot(form)) !== JSON.stringify(saved));
  const toggle = (list, v) => (list.includes(v) ? list.filter((x) => x !== v) : [...list, v]);

  function changes() {
    const f = form;
    const filter =
      f.scope === 'filter'
        ? {
            type_ids: f.types.length ? f.types : null,
            priorities: f.prios.length ? f.prios : null,
            labels: f.labels.split(',').map((s) => s.trim()).filter(Boolean),
            assignee_ids: f.people.length ? f.people : null,
            unassigned: f.unassigned,
            parent_ids: f.parents,
          }
        : null;
    if (filter && !filter.labels.length) filter.labels = null;
    return {
      name: f.name.trim(),
      swimlanes: f.swimlanes,
      ordering: f.ordering,
      hide_done_after_days: f.hideDone === '' || f.hideDone == null ? null : Number(f.hideDone),
      ...(scrum ? { sprint_manager_role: f.role, allow_parallel_sprints: f.parallel } : {}),
      filter,
      filter_oql: f.scope === 'oql' ? f.oql.trim() : null,
    };
  }

  async function save(e) {
    e.preventDefault();
    busy = true;
    errors = {};
    try {
      const b = await api.patch(`/boards/${board.id}`, changes());
      saved = formOf(b);
      form = formOf(b);
      toast.success('Board settings saved');
      onchanged();
      // A query scope is stored even when this server can't evaluate it yet.
      oqlPending = !!b.filter_oql && (await api.get(`/boards/${board.id}/view?limit=1`).then((v) => !v.filter_applied, () => false));
    } catch (err) {
      errors = err.fieldErrors ?? {};
      if (!err.fieldErrors) toast.error(`The settings weren't saved: ${errorText(err)}`);
    } finally {
      busy = false;
    }
  }

  async function remove() {
    const yes = await confirmAction({
      title: `Delete ${board.name}?`,
      body: `The board${scrum ? ', its sprints and their history' : ''} will be gone for everyone. Issues are not touched.`,
      confirmLabel: 'Delete board',
      danger: true,
    });
    if (!yes) return;
    try {
      await api.delete(`/boards/${board.id}`);
      toast.success(`${board.name} deleted`);
      await meta.loadBoards({ force: true });
      navigate(boardHref(meta.key), { replace: true });
    } catch (err) {
      toast.error(`${board.name} wasn't deleted: ${errorText(err)}`);
    }
  }

  // Leaving with unsaved edits asks first.
  $effect(() => {
    if (!generalDirty && !columnsDirty) return;
    const warn = (ev) => ev.preventDefault();
    addEventListener('beforeunload', warn);
    const stop = setLeaveGuard((href) => {
      confirmAction({ title: 'Leave without saving?', body: 'Your changes to this board are not saved yet.', confirmLabel: 'Leave', cancelLabel: 'Keep editing', danger: true }).then((yes) => yes && (stop(), navigate(href, { force: true })));
      return false;
    });
    return () => (removeEventListener('beforeunload', warn), stop());
  });

  const err = (k) => errors[k];
</script>

<div class="settings">
  <form class="card" onsubmit={save} aria-labelledby="general-title">
    <h2 id="general-title">General</h2>
    <div class="grid">
      <Input label="Name" bind:value={form.name} error={err('name')} maxlength="80" />
      <Select label="Swimlanes" bind:value={form.swimlanes} options={SWIMLANES} />
      <Select label="Card order" bind:value={form.ordering} options={ORDERINGS} hint="Board order lets this board rank cards without changing the issue list's order." />
      <Input label="Hide done cards after" type="number" min="0" max="3650" bind:value={form.hideDone} optional hint="Days after they were finished. Empty: always show them." error={err('hide_done_after_days')} />
    </div>

    {#if scrum}
      <h3>Sprints</h3>
      <div class="grid">
        <Select label="Who can start and complete sprints" bind:value={form.role} options={ROLES} error={err('sprint_manager_role')} />
        <label class="check">
          <input type="checkbox" bind:checked={form.parallel} />
          <span>Allow parallel sprints<span class="hint">More than one active sprint at a time.</span></span>
        </label>
      </div>
      {#if err('allow_parallel_sprints')}<p class="error">{err('allow_parallel_sprints')}</p>{/if}
    {/if}

    <h3>Which issues the board shows</h3>
    <div class="scopes" role="radiogroup" aria-label="Board scope">
      {#each [['all', 'All issues of the project'], ['filter', 'Issues matching a filter'], ['oql', 'Issues matching a query (OQL)']] as [id, label] (id)}
        <label class="scope" class:on={form.scope === id}><input type="radio" name="scope" value={id} bind:group={form.scope} />{label}</label>
      {/each}
    </div>
    {#if form.scope === 'filter'}
      <div class="filter">
        <fieldset>
          <legend>Types</legend>
          {#each meta.types as t (t.id)}
            <label class="chip" class:on={form.types.includes(t.id)}><input type="checkbox" checked={form.types.includes(t.id)} onchange={() => (form.types = toggle(form.types, t.id))} />{t.name}</label>
          {/each}
        </fieldset>
        <fieldset>
          <legend>Priorities</legend>
          {#each PRIORITIES as p (p.id)}
            <label class="chip" class:on={form.prios.includes(p.id)}><input type="checkbox" checked={form.prios.includes(p.id)} onchange={() => (form.prios = toggle(form.prios, p.id))} />{p.label}</label>
          {/each}
        </fieldset>
        <fieldset>
          <legend>Assignees</legend>
          {#each meta.assignable as u (u.id)}
            <label class="chip" class:on={form.people.includes(u.id)}><input type="checkbox" checked={form.people.includes(u.id)} onchange={() => (form.people = toggle(form.people, u.id))} />{u.display_name || u.username}</label>
          {/each}
          <label class="chip" class:on={form.unassigned}><input type="checkbox" bind:checked={form.unassigned} />Unassigned</label>
        </fieldset>
        <Input label="Labels" bind:value={form.labels} optional hint="Comma-separated; issues with any of them." />
        {#if form.parents?.length}<p class="hint">Also limited to {form.parents.length} parent {form.parents.length === 1 ? 'issue' : 'issues'} (set through the API).</p>{/if}
        {#if err('filter')}<p class="error">{err('filter')}</p>{/if}
      </div>
    {:else if form.scope === 'oql'}
      <Textarea label="Query" bind:value={form.oql} rows={3} class="mono" placeholder={'type = Bug AND labels in (ui, api) AND assignee = currentUser()'} error={err('filter_oql')} hint="The same query language as search. Cards outside the query leave the board." />
      {#if oqlPending}<p class="note"><Icon name="info" size={14} />Saved. This server can't evaluate queries yet, so the board shows every issue until query search is available.</p>{/if}
    {/if}

    <div class="actions">
      <Button variant="primary" type="submit" loading={busy} disabled={!generalDirty}>Save settings</Button>
      {#if generalDirty}<Button variant="ghost" onclick={() => ((form = formOf(board)), (errors = {}))}>Discard changes</Button>{/if}
    </div>
  </form>

  <div class="card">
    <ColumnEditor {board} statuses={meta.statuses} bind:dirty={columnsDirty} onsaved={onchanged} />
  </div>

  <section class="card danger" aria-labelledby="danger-title">
    <h2 id="danger-title">Delete this board</h2>
    <p class="hint">Deletes the board{scrum ? ' and its sprints' : ''} for everyone. Issues stay as they are.</p>
    <Button variant="danger" icon="trash" onclick={remove}>Delete board</Button>
  </section>
</div>

<style>
  .settings {
    display: grid;
    gap: var(--space-5);
    max-width: 1080px;
  }
  .card {
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  h2 {
    margin: 0 0 var(--space-4);
    font-size: var(--text-lg);
  }
  h3 {
    margin: var(--space-5) 0 var(--space-3);
    font-size: var(--text-md);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
    gap: var(--space-4);
  }
  .check {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    padding-top: var(--space-5);
    font-size: var(--text-sm);
  }
  .check span {
    display: grid;
  }
  .hint {
    margin: 0;
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .scopes {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
  }
  .scope,
  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1-5) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-full);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .chip {
    padding: 2px var(--space-2-5);
  }
  .scope.on,
  .chip.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .scope:focus-within,
  .chip:focus-within {
    box-shadow: 0 0 0 3px var(--focus);
  }
  .scope input,
  .chip input {
    position: absolute;
    opacity: 0;
  }
  .filter {
    display: grid;
    gap: var(--space-3);
  }
  fieldset {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    width: 100%;
    margin-bottom: var(--space-1-5);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .settings :global(textarea.mono) {
    font-family: var(--font-mono);
  }
  .note {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: var(--space-2) 0 0;
    color: var(--warn);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    gap: var(--space-2);
    margin-top: var(--space-5);
  }
  .error {
    margin: var(--space-2) 0 0;
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .danger {
    border-color: color-mix(in srgb, var(--danger) 35%, var(--border));
  }
  .danger .hint {
    margin-bottom: var(--space-3);
  }
</style>
