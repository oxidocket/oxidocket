<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Complete the active sprint: unfinished issues go to the backlog, the
  // next sprint (created if there is none) or another open sprint.
  import Button from '../components/Button.svelte';
  import Dialog from '../components/Dialog.svelte';
  import { api } from '../lib/api.js';
  import { formatCount, formatPoints } from '../lib/format.js';
  import { errorText } from '../state/issues.svelte.js';
  import { toast } from '../state/toasts.svelte.js';

  /** @type {{ open: boolean, sprint: any, sprints: any[], totals: { count: number, done: number, points: number, donePoints: number } | null, oncompleted?: () => void }} */
  let { open = $bindable(false), sprint, sprints, totals, oncompleted } = $props();

  let target = $state('next');
  let busy = $state(false);
  let error = $state('');
  $effect(() => {
    if (open) {
      // Unfinished work usually carries over to the next sprint.
      target = 'next';
      error = '';
    }
  });

  const left = $derived(totals ? totals.count - totals.done : 0);
  const next = $derived(sprints.find((s) => s.state === 'future'));
  const others = $derived(sprints.filter((s) => s.id !== sprint?.id && s.state === 'active'));
  const options = $derived([
    { value: 'backlog', label: 'The backlog' },
    { value: 'next', label: next ? `The next sprint, ${next.name}` : 'A new sprint (created for you)' },
    ...others.map((s) => ({ value: s.id, label: s.name })),
  ]);

  async function complete() {
    busy = true;
    error = '';
    try {
      await api.post(`/sprints/${sprint.id}/complete`, { move_incomplete_to: target });
      open = false;
      const where = target === 'backlog' ? 'the backlog' : target === 'next' ? (next ? next.name : 'a new sprint') : (others.find((s) => s.id === target)?.name ?? 'another sprint');
      toast.success(`${sprint.name} completed${left ? `: ${formatCount(left)} unfinished ${left === 1 ? 'issue' : 'issues'} moved to ${where}` : ''}`);
      oncompleted?.();
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog bind:open title="Complete {sprint?.name ?? 'sprint'}" size="sm">
  {#if totals}
    <dl class="stats">
      <div><dt>Done</dt><dd>{formatCount(totals.done)} <span>{formatPoints(totals.donePoints)} pts</span></dd></div>
      <div><dt>Not done</dt><dd>{formatCount(left)} <span>{formatPoints(totals.points - totals.donePoints)} pts</span></dd></div>
    </dl>
  {/if}
  {#if left}
    <fieldset class="where">
      <legend>Move the {formatCount(left)} unfinished {left === 1 ? 'issue' : 'issues'} to</legend>
      {#each options as o (o.value)}
        <label><input type="radio" name="carry" value={o.value} bind:group={target} /> {o.label}</label>
      {/each}
    </fieldset>
  {:else}
    <p class="all-done">Everything in this sprint is done.</p>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" loading={busy} onclick={complete}>Complete sprint</Button>
  {/snippet}
</Dialog>

<style>
  .stats {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-2);
    margin: 0 0 var(--space-4);
  }
  .stats div {
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background: var(--surface-2);
  }
  dt {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  dd {
    margin: 2px 0 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    font-variant-numeric: tabular-nums;
  }
  dd span {
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-regular);
  }
  .where {
    display: grid;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: 0;
    font-size: var(--text-sm);
  }
  legend {
    margin-bottom: var(--space-2);
    font-weight: var(--weight-medium);
  }
  label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .all-done {
    color: var(--text-muted);
  }
  .error {
    margin-top: var(--space-3);
    color: var(--danger);
    font-size: var(--text-sm);
  }
</style>
