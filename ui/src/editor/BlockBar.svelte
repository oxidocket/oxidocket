<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The controls of the selected picture or file, at the block. Tab goes here
  // from the text, Escape back. The edge of the block can be dragged to set
  // its width.
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Menu from '../components/Menu.svelte';
  import { LAYOUT_WIDTH } from '../lib/layoutBlocks.js';
  import { barKeys } from './barKeys.js';
  import { ALIGNS } from './toolbar.js';

  /** `block`: arrangementOf (blockCommands.js). `spot`: where the block, its room and this bar are in the editor, in pixels.
   * @type {{ block: any, spot: { top: number, left: number, width: number, height: number, room: number, bar: { top: number, left: number } },
   *          onaction: (id: string, payload?: any) => void, onask: (what: 'alt'|'label') => void, onleave: () => void }} */
  let { block, spot, onaction, onask, onleave } = $props();

  const isPicture = $derived(block.kind !== 'file');
  const what = $derived(isPicture ? 'picture' : 'file');
  const place = $derived(ALIGNS.find((a) => a.id === block.align));
  const aligns = $derived(ALIGNS.map(({ id, icon, label }) => ({ icon, label, checked: block.align === id, onSelect: () => onaction('set', { align: id }) })));
  const isFull = $derived(block.align === 'full');
  const setWidth = (width) => onaction('set', { width, ...(isFull ? { align: 'center' } : {}) });
  const widths = $derived([
    ...(isPicture ? [{ label: 'As large as it is', checked: block.kind === 'image', onSelect: () => block.kind !== 'image' && onaction('naturalSize') }] : []),
    ...LAYOUT_WIDTH.map((w) => ({ label: `${w}%`, checked: block.width === w && !isFull, onSelect: () => setWidth(w) })),
  ]);
  const width = $derived(block.width === null ? 'Auto' : isFull ? 'Full' : `${block.width}%`);
  const item = (id, label, on) => (on ? [{ label, onSelect: () => onaction(id) }] : []);
  const moves = $derived([
    ...item('moveUp', 'Move up', block.canMoveUp),
    ...item('moveDown', 'Move down', block.canMoveDown),
    ...item('besidePrevious', 'Beside the block above', block.before),
    ...item('besideNext', 'Beside the block below', block.after),
    ...item('columnLeft', 'Move one column left', block.columns?.index > 0),
    ...item('columnRight', 'Move one column right', block.columns && block.columns.index < block.columns.count - 1),
    ...item('stackColumns', 'Put columns one below the other', block.columns),
  ]);

  /** @type {HTMLElement} */ let bar;
  const { onkeydown, onfocusin, focus, refresh } = barKeys(() => bar, () => onleave());
  export { focus };
  $effect(() => {
    void block;
    refresh();
  });

  // ---- the edge ---------------------------------------------------------
  /** The width while its edge is dragged. */
  let dragged = $state(0);
  function drag(e) {
    e.preventDefault();
    const edge = e.currentTarget;
    edge.setPointerCapture(e.pointerId);
    const start = { x: e.clientX, width: spot.width };
    // A block in the middle grows on both sides.
    const pull = block.align === 'right' ? -1 : block.align === 'center' ? 2 : 1;
    edge.onpointermove = ({ clientX }) => {
      const wanted = ((start.width + pull * (clientX - start.x)) / spot.room) * 100;
      dragged = LAYOUT_WIDTH.reduce((best, w) => (Math.abs(w - wanted) < Math.abs(best - wanted) ? w : best));
    };
    edge.onpointerup = edge.onpointercancel = ({ type }) => {
      edge.onpointermove = edge.onpointerup = edge.onpointercancel = null;
      if (type === 'pointerup' && dragged && dragged !== block.width) setWidth(dragged);
      dragged = 0;
    };
  }
  const outline = $derived((dragged / 100) * spot.room);
  const outlineLeft = $derived(spot.left + ({ right: spot.width - outline, center: (spot.width - outline) / 2 }[block.align] ?? 0));
</script>

<!-- svelte-ignore a11y_interactive_supports_focus (its buttons take the focus) -->
<div bind:this={bar} class="block-bar" role="toolbar" aria-label="Controls of the {what}" style="left: {spot.bar.left}px; top: {spot.bar.top}px" {onkeydown} {onfocusin}>
  {#if block.alone}
    <Menu items={aligns} label="Place: {place?.label ?? 'in the text'}" placement="bottom-start" triggerClass="choose">
      {#snippet trigger()}<Icon name={place?.icon ?? 'align-left'} size={16} /><Icon name="chevron-down" size={12} />{/snippet}
    </Menu>
    <Menu items={widths} width={190} label="Width: {width}" placement="bottom-start" triggerClass="choose">
      {#snippet trigger()}<span class="size">{width}</span><Icon name="chevron-down" size={12} />{/snippet}
    </Menu>
  {/if}
  {#if isPicture}
    {#if block.alone}<IconButton size="sm" icon="caption" label={block.hasCaption ? 'Edit caption' : 'Add caption'} onclick={() => onaction('caption')} />{/if}
    <button type="button" class="word" class:missing={!block.alt} aria-label={block.alt ? 'Edit alt text' : 'Add alt text'} onclick={() => onask('alt')}>Alt</button>
  {:else}
    <button type="button" class="word" aria-pressed={block.view === 'preview'} onclick={() => onaction('set', { view: block.view === 'preview' ? 'card' : 'preview' })}>Preview</button>
    <IconButton size="sm" icon="pencil" label="Change the name shown" onclick={() => onask('label')} />
  {/if}
  {#if moves.length}
    <Menu items={moves} label="Move the {what}" placement="bottom-start" triggerClass="choose">
      {#snippet trigger()}<Icon name="move" size={16} /><Icon name="chevron-down" size={12} />{/snippet}
    </Menu>
  {/if}
  <IconButton size="sm" icon="trash" label="Remove the {what}" onclick={() => onaction('removeBlock')} />
</div>
{#if dragged}
  <div class="outline" style="left: {outlineLeft}px; top: {spot.top}px; width: {outline}px; height: {spot.height}px"><span>{dragged}%</span></div>
{/if}
{#if block.alone && !isFull}
  <!-- For the pointer only: the width menu does the same. -->
  <div class="edge" aria-hidden="true" style="left: {block.align === 'right' ? spot.left : spot.left + spot.width}px; top: {spot.top + spot.height / 2}px" onpointerdown={drag}></div>
{/if}

<style>
  .block-bar {
    position: absolute;
    z-index: 4;
    display: flex;
    align-items: center;
    gap: 1px;
    padding: 2px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--overlay);
    box-shadow: var(--shadow-2), var(--hairline-highlight);
  }
  .block-bar :global(.choose),
  .word {
    display: inline-flex;
    align-items: center;
    height: var(--control-sm);
    padding: 0 var(--space-1-5);
    gap: 2px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .block-bar :global(.choose:hover),
  .block-bar :global(.choose[aria-expanded='true']),
  .word:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .word[aria-pressed='true'] {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .missing::after {
    content: '';
    width: 6px;
    height: 6px;
    margin-left: 2px;
    border-radius: 50%;
    background: var(--accent);
  }
  .size {
    font-variant-numeric: tabular-nums;
  }
  .edge {
    position: absolute;
    z-index: 3;
    width: 24px;
    height: 44px;
    margin: -22px 0 0 -12px;
    cursor: ew-resize;
    touch-action: none;
  }
  .edge::after {
    content: '';
    position: absolute;
    left: 9px;
    top: 6px;
    width: 6px;
    height: 32px;
    border: 1px solid var(--surface);
    border-radius: 3px;
    background: var(--focus);
  }
  .outline {
    position: absolute;
    z-index: 3;
    border: 2px dashed var(--focus);
    border-radius: var(--radius-md);
    pointer-events: none;
  }
  .outline span {
    position: absolute;
    right: 6px;
    bottom: 6px;
    padding: 0 var(--space-1-5);
    border-radius: var(--radius-sm);
    background: var(--overlay);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
</style>
