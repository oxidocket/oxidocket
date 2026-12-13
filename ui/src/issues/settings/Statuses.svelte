<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Workflow statuses: create, rename, recolour, recategorise, reorder, and
  // delete (moving issues to a replacement).
  import { tick } from 'svelte';
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Input from '../../components/Input.svelte';
  import Select from '../../components/Select.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import ColorField from './ColorField.svelte';
  import ReplaceDialog from './ReplaceDialog.svelte';
  import { api, ApiError } from '../../lib/api.js';
  import { CATEGORIES } from '../../lib/issueFilters.js';
  import { errorText, failToast } from '../../state/issues.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ meta: any }} */
  let { meta } = $props();

  const base = $derived(`/projects/${encodeURIComponent(meta.key)}/statuses`);
  const categoryOptions = CATEGORIES.map((c) => ({ value: c.id, label: c.label }));
  let editing = $state(null);
  let draft = $state({ name: '', category: 'todo', color: '#64748b' });
  let errors = $state({});
  let busy = $state(false);
  let adding = $state({ name: '', category: 'todo', color: '#3b82f6' });
  let addErrors = $state({});
  let deleting = $state(null);
  let deleteCount = $state(null);

  // How many issues would move (shown before you confirm).
  $effect(() => {
    const s = deleting;
    deleteCount = null;
    if (!s) return;
    api
      .get(`/projects/${encodeURIComponent(meta.key)}/issues?status=${s.id}&limit=200`)
      .then((page) => (deleteCount = `${page.items.length}${page.next_cursor ? '+' : ''}`))
      .catch(() => (deleteCount = 'some'));
  });
  const sameCategory = $derived(meta.statuses.find((s) => s.id !== deleting?.id && s.category === deleting?.category));
  const lastOfCategory = $derived(!!deleting && !sameCategory);
  let deleteError = $state('');

  function edit(s) {
    editing = s.id;
    draft = { name: s.name, category: s.category, color: s.color };
    errors = {};
  }

  async function run(fn, onFieldErrors) {
    busy = true;
    try {
      await fn();
      await meta.reloadWorkflow();
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 422 && onFieldErrors) onFieldErrors(e.fieldErrors);
      else failToast('', e);
      return false;
    } finally {
      busy = false;
    }
  }

  async function save(s) {
    if (await run(() => api.patch(`${base}/${s.id}`, draft), (f) => (errors = f))) editing = null;
  }

  // In a restricted workflow a new status needs ways in and out: which
  // statuses may move into it and which it may move to (all, unless
  // unticked, so it is never stranded).
  let blockedFrom = $state(new Set());
  let blockedTo = $state(new Set());
  const flip = (set, id) => {
    const next = new Set(set);
    next.has(id) ? next.delete(id) : next.add(id);
    return next;
  };
  const moves = () => {
    if (!meta.restricted) return {};
    const ids = meta.statuses.map((s) => s.id);
    return { allow_from: ids.filter((id) => !blockedFrom.has(id)), allow_to: ids.filter((id) => !blockedTo.has(id)) };
  };

  async function add(e) {
    e.preventDefault();
    addErrors = {};
    if (await run(() => api.post(base, { ...adding, ...moves() }), (f) => (addErrors = f))) {
      blockedFrom = new Set();
      blockedTo = new Set();
      toast.success(`Added ${adding.name}`);
      adding = { name: '', category: 'todo', color: adding.color };
    }
  }

  // The buttons are disabled while saving and the list re-sorts, so focus
  // returns to the moved status's button afterwards (the other direction
  // when it reached the end).
  async function move(i, delta) {
    const ids = meta.statuses.map((s) => s.id);
    const j = i + delta;
    if (j < 0 || j >= ids.length) return;
    const id = ids[i];
    [ids[i], ids[j]] = [ids[j], ids[i]];
    await run(() => api.put(`${base}/order`, { status_ids: ids }));
    await tick();
    const button = (dir) => document.querySelector(`[data-move="${id}:${dir}"]`);
    const same = button(delta < 0 ? 'up' : 'down');
    (same && !same.disabled ? same : button(delta < 0 ? 'down' : 'up'))?.focus();
  }

  async function confirmDelete(replacement) {
    deleteError = '';
    const s = deleting;
    if (await run(() => api.delete(`${base}/${s.id}?replacement=${encodeURIComponent(replacement)}`), (f) => (deleteError = Object.values(f).flat().join(' ')))) {
      toast.success(`Deleted ${s.name}`);
      deleting = null;
    }
  }
</script>

<section class="panel card" aria-labelledby="st-h">
  <h2 id="st-h">Statuses</h2>
  <p class="lede">The steps issues move through, in board order. Each belongs to a category (to do, in progress, done) that reports and filters understand.</p>

  <ol class="list">
    {#each meta.statuses as s, i (s.id)}
      <li class:editing={editing === s.id}>
        {#if editing === s.id}
          <form class="edit" onsubmit={(e) => (e.preventDefault(), save(s))}>
            <div class="row">
              <Input label="Name" bind:value={draft.name} error={errors.name} maxlength={50} autofocus />
              <Select label="Category" bind:value={draft.category} options={categoryOptions} error={errors.category} />
            </div>
            <ColorField label="Colour" bind:value={draft.color} />
            <div class="buttons">
              <Button size="sm" variant="ghost" onclick={() => (editing = null)}>Cancel</Button>
              <Button size="sm" variant="primary" type="submit" loading={busy}>Save</Button>
            </div>
          </form>
        {:else}
          <span class="order">
            <IconButton data-move="{s.id}:up" icon="arrow-up" size="sm" label="Move {s.name} up" disabled={i === 0 || busy} onclick={() => move(i, -1)} />
            <IconButton data-move="{s.id}:down" icon="arrow-down" size="sm" label="Move {s.name} down" disabled={i === meta.statuses.length - 1 || busy} onclick={() => move(i, 1)} />
          </span>
          <Lozenge category={s.category} dotColor={s.color}>{s.name}</Lozenge>
          <span class="cat">{CATEGORIES.find((c) => c.id === s.category)?.label}</span>
          <span class="tools">
            <IconButton icon="pencil" size="sm" label="Edit {s.name}" onclick={() => edit(s)} />
            <IconButton icon="trash" size="sm" label="Delete {s.name}" disabled={meta.statuses.length < 2} onclick={() => ((deleting = s), (deleteError = ''))} />
          </span>
        {/if}
      </li>
    {/each}
  </ol>

  <form class="add" onsubmit={add}>
    <h3>Add a status</h3>
    <div class="row">
      <Input label="Name" bind:value={adding.name} error={addErrors.name} placeholder="e.g. Blocked" maxlength={50} />
      <Select label="Category" bind:value={adding.category} options={categoryOptions} error={addErrors.category} />
    </div>
    <ColorField label="Colour for the new status" bind:value={adding.color} />
    {#if meta.restricted}
      <!-- Only some moves are allowed here: say which reach the new status. -->
      <div class="moves">
        <fieldset>
          <legend>Issues can move to it from</legend>
          {#each meta.statuses as st (st.id)}
            <label><input type="checkbox" checked={!blockedFrom.has(st.id)} onchange={() => (blockedFrom = flip(blockedFrom, st.id))} />{st.name}</label>
          {/each}
        </fieldset>
        <fieldset>
          <legend>Issues in it can move to</legend>
          {#each meta.statuses as st (st.id)}
            <label><input type="checkbox" checked={!blockedTo.has(st.id)} onchange={() => (blockedTo = flip(blockedTo, st.id))} />{st.name}</label>
          {/each}
        </fieldset>
      </div>
      {#if blockedFrom.size === meta.statuses.length || blockedTo.size === meta.statuses.length}
        <p class="strand" role="status">{blockedFrom.size === meta.statuses.length ? 'Nothing could move into it.' : 'Issues in it could not move anywhere.'} You can change this later under Workflow.</p>
      {/if}
    {/if}
    <div class="buttons"><Button type="submit" icon="plus" loading={busy} disabled={!adding.name.trim()}>Add status</Button></div>
  </form>
</section>

<ReplaceDialog
  open={!!deleting}
  noun="status"
  name={deleting?.name ?? ''}
  options={meta.statuses.filter((s) => s.id !== deleting?.id).map((s) => ({ value: s.id, label: s.name }))}
  {busy}
  error={deleteError}
  count={deleteCount}
  defaultValue={sameCategory?.id}
  warning={lastOfCategory ? `This is the only ${CATEGORIES.find((c) => c.id === deleting?.category)?.label.toLowerCase()} status. Without it, no issue can be in that stage, and reports and boards lose that column.` : ''}
  onconfirm={confirmDelete}
  onclose={() => (deleting = null)}
/>

<style>
  .list {
    list-style: none;
    margin: 0 0 var(--space-6);
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-height: 48px;
    padding: var(--space-1-5) var(--space-3);
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  li.editing {
    background: var(--surface-2);
  }
  .order {
    display: inline-flex;
  }
  .cat {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .tools {
    margin-left: auto;
    display: inline-flex;
  }
  .moves {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--space-3);
  }
  .moves fieldset {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    font-size: var(--text-sm);
  }
  .moves legend {
    padding: 0 var(--space-1);
    font-weight: var(--weight-medium);
  }
  .moves label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 28px;
  }
  .strand {
    margin: 0;
    color: var(--warn);
    font-size: var(--text-sm);
  }
  .edit,
  .add {
    display: grid;
    gap: var(--space-3);
    width: 100%;
    padding: var(--space-2) 0;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 200px;
    gap: var(--space-3);
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  h3 {
    font-size: var(--text-md);
  }
  @media (max-width: 560px) {
    .row {
      grid-template-columns: 1fr;
    }
  }
</style>
