<script>
  import Dialog from '../../components/Dialog.svelte';
  import { colorLabel } from '../../lib/colors.js';
  import Button from '../../components/Button.svelte';
  import Input from '../../components/Input.svelte';
  import Textarea from '../../components/Textarea.svelte';
  import Select from '../../components/Select.svelte';
  import { ApiError } from '../../lib/api.js';
  import { focusFirstInvalid, submitOnModEnter } from '../../lib/forms.js';
  import { VISIBILITY } from '../../lib/projects.js';
  import { createProject } from '../../state/projects.svelte.js';
  import { navigate } from '../../state/nav.svelte.js';
  import { toast } from '../../state/toasts.svelte.js';

  /** @type {{ open?: boolean }} */
  let { open = $bindable(false) } = $props();

  // Swatches span the hue wheel at similar chroma so none dominates.
  const COLORS = ['#3fb889', '#4f8fd8', '#9a6fe0', '#d9594f', '#d9894a', '#d4b13f', '#3fb2c4', '#c86fae'];

  let name = $state('');
  let key = $state('');
  let keyTouched = $state(false);
  let description = $state('');
  let visibility = $state('private');
  let color = $state(COLORS[0]);
  let errors = $state({});
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    name = key = description = '';
    keyTouched = false;
    visibility = 'private';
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
      const p = await createProject({ name: name.trim(), key: key.trim(), description: description.trim() || null, visibility, color });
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

<Dialog bind:open title="Create project" description="Projects group issues, boards and sprints. You'll be its admin.">
  <form id="create-project" class="form" onsubmit={submit} {@attach submitOnModEnter} novalidate>
    <Input label="Name" bind:value={name} error={errors.name} placeholder="e.g. Payments" required autofocus maxlength={80} />
    <Input
      label="Key"
      bind:value={key}
      error={errors.key}
      hint="Prefixes issue numbers, like {key || 'PAY'}-42. 2–10 capital letters or digits."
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
      <fieldset class="colors">
        <legend>Colour</legend>
        <div class="swatches">
          {#each COLORS as c (c)}
            <label class="swatch" style:--c={c}>
              <input type="radio" name="color" value={c} bind:group={color} aria-label={colorLabel(c)} />
            </label>
          {/each}
        </div>
      </fieldset>
    </div>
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
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    min-width: 0;
  }
  legend {
    padding: 0;
    margin-bottom: var(--space-1-5);
    font-weight: var(--weight-medium);
    font-size: var(--text-sm);
  }
  .swatches {
    display: grid;
    grid-template-columns: repeat(4, 24px);
    gap: 6px;
  }
  .swatch {
    position: relative;
    width: 24px;
    height: 24px;
    border-radius: 7px;
    background: var(--c);
    cursor: pointer;
    transition: transform var(--dur-1) var(--ease-out);
  }
  .swatch:hover {
    transform: scale(1.08);
  }
  .swatch input {
    position: absolute;
    inset: 0;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .swatch:has(input:checked) {
    box-shadow:
      0 0 0 2px var(--overlay),
      0 0 0 4px var(--c);
  }
  .swatch:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 4px;
  }
  @media (max-width: 560px) {
    .row {
      grid-template-columns: 1fr;
    }
  }
</style>
