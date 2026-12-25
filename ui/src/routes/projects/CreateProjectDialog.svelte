<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Dialog from '../../components/Dialog.svelte';
  import Button from '../../components/Button.svelte';
  import Input from '../../components/Input.svelte';
  import Textarea from '../../components/Textarea.svelte';
  import Select from '../../components/Select.svelte';
  import { ApiError } from '../../lib/api.js';
  import { focusFirstInvalid, submitOnModEnter } from '../../lib/forms.js';
  import { PROJECT_COLORS, VISIBILITY, defaultVisibility, newProjectBody } from '../../lib/projects.js';
  import { instance } from '../../state/instance.svelte.js';
  import AreaSwitches from './AreaSwitches.svelte';
  import ColorSwatches from '../../components/ColorSwatches.svelte';
  import { createProject } from '../../state/projects.svelte.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ open?: boolean }} */
  let { open = $bindable(false) } = $props();

  const COLORS = PROJECT_COLORS;

  let name = $state('');
  let key = $state('');
  let keyTouched = $state(false);
  let description = $state('');
  let visibility = $state(defaultVisibility(instance));
  let color = $state(COLORS[0]);
  let tickets = $state(true);
  let pages = $state(true);
  let errors = $state({});
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    name = key = description = '';
    keyTouched = false;
    tickets = pages = true;
    visibility = defaultVisibility(instance);
    color = COLORS[Math.floor(Math.random() * COLORS.length)];
    errors = {};
  });

  /** "Mobile payments app" -> "MPA"; "Platform" -> "PLAT". */
  function suggestKey(n) {
    const words = n.toUpperCase().replace(/[^A-Z0-9 ]/g, '').split(/\s+/).filter(Boolean);
    if (!words.length) return '';
    const k = words.length > 1 ? words.map((w) => w[0]).join('') : words[0].slice(0, 4);
    return k.replace(/^[0-9]+/, '').slice(0, 10);
  }

  $effect(() => {
    if (!keyTouched) key = suggestKey(name);
  });

  async function submit(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    busy = true;
    errors = {};
    try {
      const p = await createProject(newProjectBody({ name, key, description, visibility, color, tickets, pages }));
      open = false;
      toast.success(`Created ${p.name}`);
      navigate(`/projects/${encodeURIComponent(p.key)}`);
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        focusFirstInvalid(formEl);
      }
      else toast.error(err.message);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog bind:open title="Create project" description="A project holds tickets, pages or both. You'll be its admin.">
  <form id="create-project" class="form" onsubmit={submit} {@attach submitOnModEnter} novalidate>
    <Input label="Name" bind:value={name} error={errors.name} placeholder="e.g. Payments" required autofocus maxlength={80} />
    <Input
      label="Key"
      bind:value={key}
      error={errors.key}
      hint={tickets ? `Prefixes issue numbers, like ${key || 'PAY'}-42. 2–10 capital letters or digits.` : 'Names the project in links. 2–10 capital letters or digits.'}
      required
      maxlength={10}
      class="key"
      autocapitalize="characters"
      spellcheck="false"
      oninput={() => {
        keyTouched = true;
        key = key.toUpperCase().replace(/[^A-Z0-9]/g, '');
      }}
    />
    <Textarea label="Description" bind:value={description} error={errors.description} optional rows={3} />
    <div class="row">
      <Select
        label="Who can see it"
        bind:value={visibility}
        error={errors.visibility}
        options={Object.entries(VISIBILITY).map(([value, v]) => ({ value, label: v.label }))}
      />
      <ColorSwatches bind:value={color} name="color" legend="Colour" />
    </div>
    <AreaSwitches bind:tickets bind:pages {errors} legend="What it holds" />
  </form>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form="create-project" loading={busy}>Create project</Button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .form :global(.key input) {
    font-family: var(--font-mono);
    letter-spacing: 0.04em;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-4);
    align-items: start;
  }
  @media (max-width: 560px) {
    .row {
      grid-template-columns: 1fr;
    }
  }
</style>
