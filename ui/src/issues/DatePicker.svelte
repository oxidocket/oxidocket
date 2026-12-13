<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A due-date field: shows "None" or "Dec 4 · in 3 days" (red when overdue)
  // and opens a calendar with Today, Tomorrow, Next week and Clear. One pick
  // commits once. Keyboard: arrows move by day/week, PageUp/PageDown by
  // month, Enter picks, Escape closes.
  import { tick } from 'svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import { place, viewport } from '../lib/position.js';
  import { addDays, describeDue, isoDate, monthGrid, nextMonday, parseIso, parseTypedDate } from '../lib/dates.js';

  let uid = $props.id();

  /** @type {{ value?: string|null, label: string, disabled?: boolean, done?: boolean, onselect: (iso: string|null) => void }} */
  let { value = null, label, disabled = false, done = false, onselect } = $props();

  let open = $state(false);
  let typed = $state('');
  const parsed = $derived(typed.trim() ? parseTypedDate(typed) : null);
  /** @type {HTMLInputElement} */ let typeInput = $state();
  let focusIso = $state(isoDate(new Date()));
  let pos = $state({ top: 0, left: 0 });
  let placed = $state(false);
  /** @type {HTMLButtonElement} */ let btn = $state();
  /** @type {HTMLDivElement} */ let pop = $state();

  const due = $derived(describeDue(value, { done }));
  const focused = $derived(parseIso(focusIso) ?? new Date());
  const weeks = $derived(monthGrid(focused.getFullYear(), focused.getMonth()));
  const monthLabel = $derived(focused.toLocaleDateString(undefined, { month: 'long', year: 'numeric' }));
  const today = isoDate(new Date());
  const weekdays = $derived(weeks[0].map((d) => parseIso(d.iso).toLocaleDateString(undefined, { weekday: 'narrow' })));

  export async function show() {
    if (disabled) return;
    focusIso = value && parseIso(value) ? value : today;
    typed = '';
    placed = false;
    open = true;
    await tick();
    pop?.showPopover?.();
    pos = place(btn.getBoundingClientRect(), { width: pop.offsetWidth, height: pop.offsetHeight }, 'bottom-start', viewport());
    placed = true;
    await tick();
    // Typing is quickest; arrow down reaches the calendar.
    typeInput?.focus();
  }

  function focusDay() {
    pop?.querySelector(`[data-iso="${focusIso}"]`)?.focus();
  }

  function close(restore = true) {
    open = false;
    if (restore) btn?.focus({ preventScroll: true });
  }

  function pick(iso) {
    close();
    if (iso !== value) onselect(iso);
  }

  async function moveTo(iso) {
    focusIso = iso;
    await tick();
    focusDay();
  }

  function shiftMonth(n) {
    const d = parseIso(focusIso);
    const target = new Date(d.getFullYear(), d.getMonth() + n, 1);
    const last = new Date(target.getFullYear(), target.getMonth() + 1, 0).getDate();
    moveTo(isoDate(new Date(target.getFullYear(), target.getMonth(), Math.min(d.getDate(), last))));
  }

  function onGridKey(e) {
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 }[e.key];
    if (step) moveTo(addDays(focusIso, step));
    else if (e.key === 'PageUp') shiftMonth(-1);
    else if (e.key === 'PageDown') shiftMonth(1);
    else if (e.key === 'Home') moveTo(addDays(focusIso, -((focused.getDay() + 6) % 7)));
    else if (e.key === 'End') moveTo(addDays(focusIso, 6 - ((focused.getDay() + 6) % 7)));
    else return;
    e.preventDefault();
  }

  function onTypeKey(e) {
    if (e.key === 'Enter') {
      e.preventDefault();
      if (parsed) pick(parsed);
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (parsed) focusIso = parsed;
      tick().then(focusDay);
    }
  }

  // Follow what is typed in the calendar.
  $effect(() => {
    if (parsed) focusIso = parsed;
  });

  function onPopKey(e) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  }

  function onWindowPointer(e) {
    if (open && !pop?.contains(e.target) && !btn?.contains(e.target)) close(false);
  }
</script>

<svelte:window onpointerdown={onWindowPointer} />

<button
  bind:this={btn}
  type="button"
  class="trigger"
  class:overdue={due.overdue}
  aria-haspopup="dialog"
  aria-expanded={open}
  aria-label="{label}: {due.text}{due.overdue ? ', overdue' : ''}"
  {disabled}
  onclick={(e) => {
    e.stopPropagation();
    open ? close() : show();
  }}
>
  <Icon name="calendar" size={15} />
  <span class:none={!value}>{due.text}</span>
</button>

{#if open}
  <div
    bind:this={pop}
    class="pop"
    popover="manual"
    role="dialog"
    aria-label="Choose {label.toLowerCase()}"
    tabindex="-1"
    style:top="{pos.top}px"
    style:left="{pos.left}px"
    style:visibility={placed ? null : 'hidden'}
    onkeydown={onPopKey}
  >
    <label class="typed">
      <span class="visually-hidden">Type a date</span>
      <input
        bind:this={typeInput}
        bind:value={typed}
        placeholder="Type a date: fri, 12/25, in 3 days"
        autocomplete="off"
        spellcheck="false"
        aria-describedby="{uid}-typed"
        onkeydown={onTypeKey}
      />
    </label>
    <p class="typed-hint" id="{uid}-typed" aria-live="polite">
      {#if !typed.trim()}Or pick below.{:else if parsed}Enter for {describeDue(parsed).text}{:else}Not a date I know.{/if}
    </p>
    <div class="quick">
      <button type="button" onclick={() => pick(today)}>Today</button>
      <button type="button" onclick={() => pick(addDays(today, 1))}>Tomorrow</button>
      <button type="button" onclick={() => pick(nextMonday())}>Next week</button>
      <button type="button" class="clear" disabled={!value} onclick={() => pick(null)}>Clear</button>
    </div>
    <div class="head">
      <IconButton icon="chevron-left" size="sm" label="Previous month" onclick={() => shiftMonth(-1)} />
      <strong id="{uid}-month" aria-live="polite">{monthLabel}</strong>
      <IconButton icon="chevron-right" size="sm" label="Next month" onclick={() => shiftMonth(1)} />
    </div>
    <table role="grid" aria-labelledby="{uid}-month" onkeydown={onGridKey}>
      <thead>
        <tr>{#each weekdays as w, i (i)}<th scope="col" aria-hidden="true">{w}</th>{/each}</tr>
      </thead>
      <tbody>
        {#each weeks as week, wi (wi)}
          <tr>
            {#each week as d (d.iso)}
              <td>
                <button
                  type="button"
                  data-iso={d.iso}
                  class="day"
                  class:out={!d.inMonth}
                  class:today={d.iso === today}
                  class:chosen={d.iso === value}
                  tabindex={d.iso === focusIso ? 0 : -1}
                  aria-pressed={d.iso === value}
                  aria-label={parseIso(d.iso).toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' })}
                  onclick={() => pick(d.iso)}
                >
                  {Number(d.iso.slice(8))}
                </button>
              </td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  .trigger {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 32px;
    padding: var(--space-1) var(--space-2);
    margin-left: calc(-1 * var(--space-2));
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .trigger :global(.icon) {
    color: var(--text-muted);
  }
  .trigger:not(:disabled):hover,
  .trigger[aria-expanded='true'] {
    background: var(--surface-3);
  }
  .trigger:disabled {
    cursor: default;
  }
  .overdue,
  .overdue :global(.icon) {
    color: var(--danger);
  }
  .none {
    color: var(--text-faint);
  }
  .pop {
    position: fixed;
    inset: auto;
    margin: 0;
    padding: var(--space-2);
    width: 272px;
    color: var(--text);
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
    z-index: var(--z-popover);
  }
  .typed input {
    width: 100%;
    height: 32px;
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text);
  }
  .typed input:focus-visible {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .typed-hint {
    min-height: 1.4em;
    margin: var(--space-1) 0 var(--space-2);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .quick {
    display: grid;
    grid-template-columns: repeat(4, auto);
    gap: var(--space-1);
    padding-bottom: var(--space-2);
    border-bottom: 1px solid var(--border);
  }
  .quick button {
    height: 26px;
    padding: 0 var(--space-1-5);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .quick button:hover:not(:disabled) {
    background: var(--surface-3);
  }
  .quick .clear {
    color: var(--danger);
  }
  .quick button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--space-2) 0 var(--space-1);
    font-size: var(--text-sm);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    table-layout: fixed;
  }
  th {
    height: 24px;
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--text-muted);
  }
  td {
    padding: 1px;
    text-align: center;
  }
  .day {
    width: 100%;
    aspect-ratio: 1;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
    cursor: pointer;
  }
  .day:hover {
    background: var(--surface-3);
  }
  .day.out {
    color: var(--text-faint);
  }
  .day.today {
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .day.chosen {
    background: var(--accent-solid);
    color: var(--on-accent);
    font-weight: var(--weight-semibold);
  }
</style>
