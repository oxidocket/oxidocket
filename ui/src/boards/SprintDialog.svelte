<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Edit a sprint's name, goal and dates, or start it (the same form, with
  // dates required). Starting records the committed scope, so the planned
  // points are shown against the team's recent velocity.
  import Button from '../components/Button.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Textarea from '../components/Textarea.svelte';
  import { api } from '../lib/api.js';
  import { addDays, parseIso } from '../lib/dates.js';
  import { capacityNote, todayIso } from '../lib/board/sprints.js';
  import { errorText } from '../state/issues.svelte.js';
  import { toast } from '../state/toasts.svelte.js';

  /**
   * @type {{ open: boolean, mode: 'edit'|'start', sprint: any, planned?: { count: number, points: number },
   *          velocity?: any, onsaved?: () => void }}
   */
  let { open = $bindable(false), mode, sprint, planned, velocity, onsaved } = $props();

  let name = $state('');
  let goal = $state('');
  let start = $state('');
  let end = $state('');
  let busy = $state(false);
  let error = $state('');
  let errors = $state({});

  $effect(() => {
    if (!open || !sprint) return;
    name = sprint.name;
    goal = sprint.goal ?? '';
    if (mode === 'start') {
      // Starting means today; keep the planned length (two weeks if none).
      const planned = sprint.start_date && sprint.end_date ? Math.round((parseIso(sprint.end_date) - parseIso(sprint.start_date)) / 86_400_000) : 13;
      start = todayIso();
      end = addDays(start, Math.max(0, planned));
    } else {
      start = sprint.start_date ?? '';
      end = sprint.end_date ?? '';
    }
    error = '';
    errors = {};
  });

  const note = $derived(mode === 'start' && planned ? capacityNote(planned.points, velocity) : null);

  async function submit(e) {
    e.preventDefault();
    if (mode === 'start' && (!start || !end)) return (errors = { end_date: ['Pick the dates the sprint runs'] });
    busy = true;
    error = '';
    errors = {};
    try {
      const changes = {};
      if (name.trim() !== sprint.name) changes.name = name.trim();
      if (goal.trim() !== (sprint.goal ?? '')) changes.goal = goal.trim();
      if (mode === 'edit') {
        if ((start || null) !== (sprint.start_date ?? null)) changes.start_date = start || null;
        if ((end || null) !== (sprint.end_date ?? null)) changes.end_date = end || null;
      }
      if (Object.keys(changes).length) await api.patch(`/sprints/${sprint.id}`, changes);
      if (mode === 'start') {
        await api.post(`/sprints/${sprint.id}/start`, { start_date: start, end_date: end });
        toast.success(`${name.trim() || sprint.name} started`);
      }
      open = false;
      onsaved?.();
    } catch (err) {
      errors = err.fieldErrors ?? {};
      error = Object.keys(errors).length ? '' : errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog bind:open title={mode === 'start' ? `Start ${sprint?.name ?? 'sprint'}` : `Edit ${sprint?.name ?? 'sprint'}`} size="md">
  <form id="sprint-form" class="form" onsubmit={submit}>
    {#if mode === 'start' && planned}
      <p class="scope">
        <strong>{planned.count}</strong> {planned.count === 1 ? 'issue' : 'issues'}, <strong>{planned.points}</strong> points planned.
        {#if !planned.count}Add issues from the backlog first, or start it empty.{/if}
      </p>
      {#if note}<p class="note {note.tone}"><Icon name={note.tone === 'warn' ? 'alert' : 'info'} size={14} />{note.text}.</p>{/if}
    {/if}
    <Input label="Name" bind:value={name} error={errors.name} />
    <Textarea label="Goal" bind:value={goal} optional rows={2} error={errors.goal} placeholder="What should this sprint achieve?" />
    <div class="dates">
      <Input type="date" label="Start" bind:value={start} error={errors.start_date} optional={mode === 'edit'} />
      <Input type="date" label="End" bind:value={end} error={errors.end_date} optional={mode === 'edit'} min={start || undefined} />
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form="sprint-form" loading={busy}>{mode === 'start' ? 'Start sprint' : 'Save'}</Button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .dates {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3);
  }
  .scope {
    margin: 0;
    font-size: var(--text-sm);
  }
  .note {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: calc(-1 * var(--space-2)) 0 0;
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .note.warn {
    color: var(--warn);
  }
  .error {
    color: var(--danger);
    font-size: var(--text-sm);
  }
</style>
