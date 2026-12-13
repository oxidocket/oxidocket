<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Create a board (project admins): Kanban for continuous flow, Scrum for
  // sprints. Columns start as one per workflow status; edit them in the
  // board settings.
  import Button from '../components/Button.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Select from '../components/Select.svelte';
  import { api } from '../lib/api.js';
  import { errorText } from '../state/issues.svelte.js';
  import { SWIMLANES } from './options.js';

  /** @type {{ open: boolean, projectKey: string, oncreated: (board: any) => void }} */
  let { open = $bindable(false), projectKey, oncreated } = $props();

  let name = $state('');
  let kind = $state('kanban');
  let swimlanes = $state('none');
  let busy = $state(false);
  let error = $state('');
  let nameError = $state('');

  $effect(() => {
    if (open) {
      name = '';
      kind = 'kanban';
      swimlanes = 'none';
      error = nameError = '';
    }
  });

  async function submit(e) {
    e.preventDefault();
    if (!name.trim()) return (nameError = 'Give the board a name');
    busy = true;
    error = nameError = '';
    try {
      const board = await api.post(`/projects/${encodeURIComponent(projectKey)}/boards`, { name: name.trim(), kind, swimlanes });
      open = false;
      oncreated(board);
    } catch (err) {
      nameError = err.fieldErrors?.name?.[0] ?? '';
      error = nameError ? '' : errorText(err);
    } finally {
      busy = false;
    }
  }

  const KINDS = [
    { id: 'kanban', title: 'Kanban', icon: 'board', text: 'Continuous flow with WIP limits. Work moves across columns as it happens.' },
    { id: 'scrum', title: 'Scrum', icon: 'flag', text: 'Plan work into sprints from a backlog, then track the active sprint.' },
  ];
</script>

<Dialog bind:open title="Create a board" description="Columns start as one per workflow status. You can rename, merge and limit them later." size="md">
  <form id="create-board" onsubmit={submit} class="form">
    <Input label="Name" bind:value={name} error={nameError} placeholder="e.g. Team board" autofocus />
    <fieldset class="kinds">
      <legend>Type</legend>
      {#each KINDS as k (k.id)}
        <label class="kind" class:on={kind === k.id}>
          <input type="radio" name="kind" value={k.id} bind:group={kind} />
          <Icon name={k.icon} size={20} />
          <span><strong>{k.title}</strong><span class="muted">{k.text}</span></span>
        </label>
      {/each}
    </fieldset>
    <Select label="Swimlanes" bind:value={swimlanes} options={SWIMLANES} />
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form="create-board" loading={busy}>Create board</Button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .kinds {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    margin-bottom: var(--space-1-5);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .kind {
    display: flex;
    gap: var(--space-2-5);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    cursor: pointer;
  }
  .kind.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .kind:focus-within {
    box-shadow: 0 0 0 3px var(--focus);
  }
  .kind input {
    position: absolute;
    opacity: 0;
  }
  .kind span {
    display: grid;
    gap: 2px;
    font-size: var(--text-sm);
  }
  .muted {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .error {
    color: var(--danger);
    font-size: var(--text-sm);
  }
  @media (max-width: 560px) {
    .kinds {
      grid-template-columns: 1fr;
    }
  }
</style>
