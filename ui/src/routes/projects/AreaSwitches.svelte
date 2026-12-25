<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The Tickets and Pages switches of a project. The last one that is on
  // cannot be switched off: a project needs at least one.
  import Switch from '../../components/Switch.svelte';

  /** @type {{ tickets?: boolean, pages?: boolean, disabled?: boolean, errors?: Record<string, string[]>, legend: string, hideLegend?: boolean, onchange?: (patch: { tickets_enabled?: boolean, pages_enabled?: boolean }) => void }} */
  let { tickets = $bindable(true), pages = $bindable(true), disabled = false, errors = {}, legend, hideLegend = false, onchange } = $props();

  const uid = $props.id();
  const problem = $derived((errors.tickets_enabled ?? errors.pages_enabled)?.[0]);
</script>

<fieldset>
  <legend class:visually-hidden={hideLegend}>{legend}</legend>
  <div class="area">
    <Switch bind:checked={tickets} disabled={disabled || (tickets && !pages)} describedby="{uid}-tickets" onchange={(on) => onchange?.({ tickets_enabled: on })}>Tickets</Switch>
    <p id="{uid}-tickets">Issues, boards and sprints.{#if tickets && !pages}{' '}Turn on pages first to turn this off.{/if}</p>
  </div>
  <div class="area">
    <Switch bind:checked={pages} disabled={disabled || (pages && !tickets)} describedby="{uid}-pages" onchange={(on) => onchange?.({ pages_enabled: on })}>Pages</Switch>
    <p id="{uid}-pages">Documents, arranged in a tree.{#if pages && !tickets}{' '}Turn on tickets first to turn this off.{/if}</p>
  </div>
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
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
  legend {
    margin-bottom: var(--space-3);
    padding: 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .area p {
    /* Under the label, clear of the switch's track. */
    margin: var(--space-1) 0 0 calc(36px + var(--space-2-5));
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .problem {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--danger);
  }
</style>
