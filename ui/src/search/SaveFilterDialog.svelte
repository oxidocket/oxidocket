<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Save a query as a filter, or rename and share an existing one.
  import Dialog from '../components/Dialog.svelte';
  import { hasTickets } from '../lib/projects.js';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Textarea from '../components/Textarea.svelte';
  import Select from '../components/Select.svelte';
  import { projects, loadProjects } from '../state/projects.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { saveFilter, VISIBILITY } from './filters.js';

  /**
   * `filter` to edit (name, description, sharing); otherwise a new filter for `oql`.
   * @type {{ open?: boolean, filter?: any, oql?: string, onsaved?: (f: any) => void }}
   */
  let { open = $bindable(false), filter = null, oql = '', onsaved } = $props();

  const formId = $props.id();
  let form = $state({ name: '', description: '', visibility: 'private', project: '' });
  let errors = $state({});
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    loadProjects();
    form = {
      name: filter?.name ?? '',
      description: filter?.description ?? '',
      visibility: filter?.visibility ?? 'private',
      project: filter?.project?.key ?? '',
    };
    errors = {};
  });

  const projectOptions = $derived([
    { value: '', label: 'Choose a project' },
    ...projects.items.filter((p) => (hasTickets(p) && !p.is_archived) || p.key === form.project).map((p) => ({ value: p.key, label: `${p.name} (${p.key})` })),
  ]);

  async function submit(e) {
    e.preventDefault();
    busy = true;
    errors = {};
    const body = {
      name: form.name.trim(),
      description: form.description.trim(),
      visibility: form.visibility,
      ...(form.visibility === 'project' ? { project: form.project } : {}),
      ...(filter ? {} : { oql }),
    };
    if (form.visibility === 'project' && !form.project) {
      errors = { project: ['Choose the project to share with.'] };
      busy = false;
      return;
    }
    try {
      const saved = await saveFilter(filter?.id, body);
      toast.success(filter ? `Saved “${saved.name}”` : `Saved “${saved.name}” to your filters`);
      open = false;
      onsaved?.(saved);
    } catch (err) {
      const oqlError = err?.problem?.oql_error;
      errors = { ...err.fieldErrors, ...(oqlError ? { oql: [oqlError.message] } : {}) };
      if (!Object.keys(errors).length) errors = { form: [err.message] };
    } finally {
      busy = false;
    }
  }
</script>

<Dialog bind:open title={filter ? 'Filter details' : 'Save as filter'} description={filter ? 'Rename it, describe it, or change who can use it.' : 'Keep this query to run again, star it, or share it.'}>
  <form id={formId} class="form" onsubmit={submit} novalidate>
    <Input label="Name" bind:value={form.name} required maxlength="100" error={errors.name} autocomplete="off" />
    <Textarea label="Description" optional bind:value={form.description} rows={2} error={errors.description} />
    <Select label="Who can use it" bind:value={form.visibility} options={VISIBILITY} error={errors.visibility} hint="Sharing shares the query. Everyone who runs it sees only the issues they can access." />
    {#if form.visibility === 'project'}
      <Select label="Project" bind:value={form.project} options={projectOptions} error={errors.project} />
    {/if}
    {#if errors.oql}<p class="err" role="alert">The query can’t be saved: {errors.oql[0]}</p>{/if}
    {#if errors.form}<p class="err" role="alert">{errors.form[0]}</p>{/if}
  </form>
  {#snippet footer()}
    <Button onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form={formId} loading={busy}>{filter ? 'Save changes' : 'Save filter'}</Button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .err {
    color: var(--danger);
    font-size: var(--text-sm);
  }
</style>
