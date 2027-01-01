<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What of a project everyone can read without signing on. An administrator has to
  // allow it first; what is public can be made private again at any time.
  import Switch from '../../components/Switch.svelte';

  /** `allowed`: the instance setting. `tickets` and `pages`: which areas are on.
   * @type {{ project: any, allowed: boolean, tickets: boolean, pages: boolean, disabled?: boolean, onchange: (patch: { tickets_public?: boolean, pages_public?: boolean }) => Promise<any> }} */
  let { project, allowed, tickets, pages, disabled = false, onchange } = $props();

  const uid = $props.id();
  let on = $state({ tickets_public: false, pages_public: false });
  const show = () => (on = { tickets_public: !!project.tickets_public, pages_public: !!project.pages_public });
  $effect(show);
  /** Goes back if the server refuses. */
  const change = (patch) => onchange(patch).then(show, show);
</script>

{#snippet area(field, label, hint, isOn)}
  <div class="area">
    <Switch bind:checked={on[field]} disabled={disabled || (!on[field] && !(allowed && isOn))} describedby="{uid}-{field}" onchange={(value) => change({ [field]: value })}>{label}</Switch>
    <p id="{uid}-{field}">{hint}{#if !isOn}{' '}They are turned off in this project, so nobody sees them now.{/if}</p>
  </div>
{/snippet}

{#if !allowed}
  <p class="off" role="note">An administrator has switched this off for the whole instance. Nothing is public now{on.tickets_public || on.pages_public ? ', but what is on here becomes public if they allow it' : ''}.</p>
{/if}
<fieldset>
  <legend class="visually-hidden">What everyone can read</legend>
  {@render area('tickets_public', 'Public issues', 'With their comments and files.', tickets)}
  {@render area('pages_public', 'Public pages', 'As they are now, with their files. Not their history or the trash.', pages)}
</fieldset>

<style>
  fieldset {
    display: grid;
    gap: var(--space-4);
    margin: 0;
    padding: 0;
    border: 0;
    min-inline-size: 0;
  }
  .area p {
    /* Under the label, clear of the switch's track. */
    margin: 0 0 0 calc(36px + var(--space-2-5));
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .off {
    margin: 0 0 var(--space-4);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    font-size: var(--text-sm);
  }
</style>
