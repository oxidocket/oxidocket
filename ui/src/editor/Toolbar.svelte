<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The rich editor's toolbar: one tab stop, arrow keys inside (WAI-ARIA toolbar).
  import IconButton from '../components/IconButton.svelte';
  import Icon from '../components/Icon.svelte';
  import Menu from '../components/Menu.svelte';
  import { BUTTONS, INSERT, IN_TABLE, STYLES, kindItems, orderItems } from './toolbar.js';

  /** `format`: what is on at the selection (rich.js). `narrow`: move the rarer buttons into the menu.
   * @type {{ format: { on: Record<string, boolean>, style: string, inTable: boolean, order: () => any }, narrow: boolean, controls: string,
   *          onaction: (id: string) => void, onleave: () => void }} */
  let { format, narrow, controls, onaction, onleave } = $props();

  const RARE = ['strike', 'code', 'numbers'];
  const groups = $derived(BUTTONS.map((g) => (narrow ? g.filter((b) => !RARE.includes(b.id)) : g)));
  const item = ({ id, label, icon, shortcut, danger, checked }) => ({ label, icon, shortcut, danger, checked, onSelect: () => onaction(id) });
  const styles = $derived(STYLES.map((s) => ({ ...item(s), checked: format.style === s.id })));
  // Found when the menu is open: it takes a look at the whole column.
  const order = $derived(format.inTable ? format.order() : null);
  const more = $derived([
    ...(narrow ? [...BUTTONS.flat().filter((b) => RARE.includes(b.id)).map(item), { separator: true }] : []),
    ...(format.inTable ? [{ heading: 'Table' }, ...IN_TABLE.map(item), ...(order ? [{ heading: `For readers, sort by ${order.name}` }, ...orderItems(order).map(item), ...(order.dir ? [{ heading: `Values in ${order.name} are` }, ...kindItems(order).map(item)] : [])] : [])] : INSERT.map(item)),
  ]);

  /** @type {HTMLElement} */ let bar;
  const stops = () => [...bar.querySelectorAll(':scope > button, :scope > .group > button')];
  /** Only one button is in the tab order: the one used last. */
  let stop = $state(0);
  $effect(() => {
    narrow;
    const all = stops();
    all.forEach((b, i) => (b.tabIndex = i === Math.min(stop, all.length - 1) ? 0 : -1));
  });

  function onkeydown(e) {
    const all = stops();
    const i = all.indexOf(document.activeElement);
    if (i < 0) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      return onleave();
    }
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: all.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    all[(to + all.length) % all.length].focus();
  }

  export const focus = () => stops()[stop]?.focus();
</script>

<!-- svelte-ignore a11y_interactive_supports_focus (its buttons take the focus) -->
<div bind:this={bar} class="toolbar" role="toolbar" aria-label="Formatting" aria-keyshortcuts="Alt+F10" aria-controls={controls} {onkeydown} onfocusin={(e) => (stop = Math.max(0, stops().indexOf(e.target)))}>
  <Menu items={styles} label="Text style: {STYLES.find((s) => s.id === format.style)?.label ?? 'Heading'}" placement="bottom-start" triggerClass="text-style">
    {#snippet trigger()}
      <span class="style-name" class:short={narrow}>{narrow ? (format.style === 'text' ? 'T' : format.style.toUpperCase()) : (STYLES.find((s) => s.id === format.style)?.label ?? 'Heading')}</span>
      <Icon name="chevron-down" size={14} />
    {/snippet}
  </Menu>
  {#each groups as group, i (i)}
    <div class="group">
      {#each group as b (b.id)}
        <!-- mousedown would take the focus, and with it the selection, out of the text -->
        <IconButton icon={b.icon} label={b.label} shortcut={b.shortcut} size="sm" pressed={!!format.on[b.id]} onmousedown={(e) => e.preventDefault()} onclick={() => onaction(b.id)} />
      {/each}
    </div>
  {/each}
  <Menu items={more} label={format.inTable ? 'Table and more' : 'Insert'} placement="bottom-start" triggerClass="text-insert">
    {#snippet trigger()}<Icon name={format.inTable ? 'table' : 'plus'} size={16} />{#if !narrow}<Icon name="chevron-down" size={14} />{/if}{/snippet}
  </Menu>
</div>

<style>
  .toolbar,
  .group {
    display: flex;
    align-items: center;
    gap: 1px;
    min-width: 0;
  }
  .group,
  .toolbar > :global(.text-insert) {
    position: relative;
    margin-left: var(--space-2);
  }
  .group::before,
  .toolbar > :global(.text-insert)::before {
    content: '';
    position: absolute;
    left: calc(-1 * var(--space-1));
    top: 7px;
    bottom: 7px;
    width: 1px;
    background: var(--border-strong);
  }
  .toolbar :global(:is(.text-style, .text-insert)) {
    height: var(--control-sm);
    padding: 0 var(--space-1-5);
    gap: var(--space-1);
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .toolbar :global(:is(.text-style, .text-insert):hover),
  .toolbar :global(:is(.text-style, .text-insert)[aria-expanded='true']) {
    background: var(--surface-3);
    color: var(--text);
  }
  .toolbar :global(.icon-btn:hover) {
    background: var(--surface-3);
  }
  .toolbar :global(.icon-btn[aria-pressed='true']) {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .style-name {
    min-width: 62px;
    text-align: left;
    white-space: nowrap;
  }
  .style-name.short {
    min-width: 16px;
    text-align: center;
  }
</style>
