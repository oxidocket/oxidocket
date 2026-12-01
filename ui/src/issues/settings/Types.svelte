<script>
  // Issue types: name, icon, colour and hierarchy level (epic above story
  // above sub-task). Deleting one moves its issues to a replacement.
  import Button from '../../components/Button.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Input from '../../components/Input.svelte';
  import Select from '../../components/Select.svelte';
  import TypeIcon from '../TypeIcon.svelte';
  import ColorField from './ColorField.svelte';
  import ReplaceDialog from './ReplaceDialog.svelte';
  import { api, ApiError } from '../../lib/api.js';
  import { errorText, failToast } from '../../state/issues.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ meta: any }} */
  let { meta } = $props();

  const ICONS = ['check-square', 'bookmark', 'bug', 'bolt', 'subtask', 'ticket', 'layers', 'sparkle', 'shield'];
  const LEVELS = [
    { value: '1', label: 'Parent: groups other issues (like an epic)' },
    { value: '0', label: 'Standard (story, task, bug)' },
    { value: '-1', label: 'Child: a step within another issue (like a sub-task)' },
  ];
  const levelLabel = (l) => LEVELS.find((x) => Number(x.value) === l)?.label ?? `Level ${l}`;
  const base = $derived(`/projects/${encodeURIComponent(meta.key)}/issue-types`);
  const types = $derived([...meta.types].sort((a, b) => b.level - a.level || a.position - b.position));

  let editing = $state(null);
  let draft = $state({ name: '', icon: 'ticket', color: '#3b82f6', level: '0' });
  let errors = $state({});
  let busy = $state(false);
  let adding = $state({ name: '', icon: 'ticket', color: '#06b6d4', level: '0' });
  let addErrors = $state({});
  let deleting = $state(null);
  let deleteError = $state('');

  const body = (d) => ({ name: d.name, icon: d.icon, color: d.color, level: Number(d.level) });

  async function run(fn, onFieldErrors) {
    busy = true;
    try {
      await fn();
      await meta.reloadTypes();
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 422 && onFieldErrors) onFieldErrors(e.fieldErrors);
      else failToast('', e);
      return false;
    } finally {
      busy = false;
    }
  }

  function edit(t) {
    editing = t.id;
    draft = { name: t.name, icon: t.icon, color: t.color, level: String(t.level) };
    errors = {};
  }

  async function save(t) {
    if (await run(() => api.patch(`${base}/${t.id}`, body(draft)), (f) => (errors = f))) editing = null;
  }

  async function add(e) {
    e.preventDefault();
    addErrors = {};
    if (await run(() => api.post(base, body(adding)), (f) => (addErrors = f))) {
      toast.success(`Added ${adding.name}`);
      adding = { ...adding, name: '' };
    }
  }

  async function confirmDelete(replacement) {
    deleteError = '';
    const t = deleting;
    if (await run(() => api.delete(`${base}/${t.id}?replacement=${encodeURIComponent(replacement)}`), (f) => (deleteError = Object.values(f).flat().join(' ')))) {
      toast.success(`Deleted ${t.name}`);
      deleting = null;
    }
  }
</script>

{#snippet iconChoice(d)}
  <div class="icons" role="radiogroup" aria-label="Icon">
    {#each ICONS as icon (icon)}
      <button type="button" role="radio" aria-checked={d.icon === icon} aria-label={icon} class="ic" onclick={() => (d.icon = icon)}>
        <TypeIcon type={{ name: icon, icon, color: d.color }} tip={false} />
      </button>
    {/each}
  </div>
{/snippet}

<section class="panel card" aria-labelledby="ty-h">
  <h2 id="ty-h">Issue types</h2>
  <p class="lede">What kinds of work this project tracks. The level sets the hierarchy: an issue's parent must be a level above it.</p>

  <ul class="list">
    {#each types as t (t.id)}
      <li class:editing={editing === t.id}>
        {#if editing === t.id}
          <form class="edit" onsubmit={(e) => (e.preventDefault(), save(t))}>
            <div class="row">
              <Input label="Name" bind:value={draft.name} error={errors.name} maxlength={50} autofocus />
              <Select label="Level" bind:value={draft.level} options={LEVELS} error={errors.level} />
            </div>
            {@render iconChoice(draft)}
            <ColorField label="Colour" bind:value={draft.color} />
            <div class="buttons">
              <Button size="sm" variant="ghost" onclick={() => (editing = null)}>Cancel</Button>
              <Button size="sm" variant="primary" type="submit" loading={busy}>Save</Button>
            </div>
          </form>
        {:else}
          <TypeIcon type={t} size={18} />
          <strong>{t.name}</strong>
          <span class="lvl">{levelLabel(t.level)}</span>
          <span class="tools">
            <IconButton icon="pencil" size="sm" label="Edit {t.name}" onclick={() => edit(t)} />
            <IconButton icon="trash" size="sm" label="Delete {t.name}" disabled={meta.types.length < 2} onclick={() => ((deleting = t), (deleteError = ''))} />
          </span>
        {/if}
      </li>
    {/each}
  </ul>

  <form class="add" onsubmit={add}>
    <h3>Add an issue type</h3>
    <div class="row">
      <Input label="Name" bind:value={adding.name} error={addErrors.name} placeholder="e.g. Spike" maxlength={50} />
      <Select label="Level" bind:value={adding.level} options={LEVELS} error={addErrors.level} />
    </div>
    {@render iconChoice(adding)}
    <ColorField label="Colour for the new type" bind:value={adding.color} />
    <div class="buttons"><Button type="submit" icon="plus" loading={busy} disabled={!adding.name.trim()}>Add type</Button></div>
  </form>
</section>

<ReplaceDialog
  open={!!deleting}
  noun="type"
  name={deleting?.name ?? ''}
  options={meta.types.filter((t) => t.id !== deleting?.id).map((t) => ({ value: t.id, label: t.name }))}
  {busy}
  error={deleteError}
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
  .lvl {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .tools {
    margin-left: auto;
    display: inline-flex;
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
    grid-template-columns: minmax(0, 1fr) 260px;
    gap: var(--space-3);
  }
  .icons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .ic {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    cursor: pointer;
  }
  .ic[aria-checked='true'] {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px var(--accent-soft);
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
