<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The tree of pages, in the sidebar and as the outline of a project. The
  // ARIA tree pattern: one stop for Tab, arrows walk and open branches. Pages
  // move by dragging, or by keyboard: Space picks one up, arrows place it,
  // Space drops it and Escape puts it back.
  //
  // Rows have a fixed height and only those in view are in the document, so
  // thousands of pages scroll like ten.
  import { tick, untrack } from 'svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Menu from '../components/Menu.svelte';
  import { createPointerDrag, scrollablesAt } from '../boards/pointerDrag.js';
  import { visibleRows } from '../lib/board/virtual.js';
  import { giveFocus } from '../lib/a11y.js';
  import { relativeTime } from '../lib/format.js';
  import { buildPath } from '../lib/pages/paths.js';
  import { applyMove, buildTree, depthAt, describePlace, dropAt, indentOf, lineOf, placeOf, step, treeRows } from '../lib/pages/tree.js';
  import { tooltip } from '../lib/tooltip.js';
  import { navigate } from '../state/nav.svelte.js';
  import { newPage, pageMenu } from './actions.svelte.js';

  /** `outline`: the large one, with dates.
   * @type {{ home: import('./home.svelte.js').Home, label: string, currentId?: string|null, outline?: boolean }} */
  let { home, label, currentId = null, outline = false } = $props();
  const store = $derived(home.store);
  const canEdit = $derived(home.canEdit);

  const uid = $props.id();
  const rowHeight = $derived(outline ? 40 : 30);

  /** The page moving by keyboard, and where it would go. @type {{ id: string, place: any } | null} */
  let grab = $state.raw(null);
  /** The page under the pointer while dragging. @type {{ id: string, x: number, y: number, target: any } | null} */
  let drag = $state.raw(null);
  let renaming = $state(/** @type {string|null} */ (null));
  let draft = $state('');
  let hovered = $state(/** @type {string|null} */ (null));
  let focusId = $state(/** @type {string|null} */ (null));
  let spoken = $state('');

  const shown = $derived(grab ? buildTree(applyMove(store.nodes, store.tree, grab.id, grab.place)) : store.tree);
  const rows = $derived(treeRows(shown, grab?.place.parent ? new Set([...store.expanded, grab.place.parent]) : store.expanded));
  const indexOf = $derived(new Map(rows.map((r, i) => [r.node.id, i])));
  /** The one row Tab stops at. */
  const stop = $derived([focusId, currentId].find((id) => id && indexOf.has(id)) ?? rows[0]?.node.id ?? null);

  const hrefOf = (node) => buildPath(home.base, [...lineOf(store.tree, node.id), node].map((n) => n.slug), node.short_id);

  // ---- Which rows are in the document ----
  /** @type {HTMLElement} */ let root = $state();
  let view = $state.raw({ top: 0, height: 0 });
  const windowed = $derived(visibleRows({ scrollTop: view.top, viewport: view.height, rowHeight, count: rows.length, overscan: 8, pinned: [stop, renaming, drag?.id].map((id) => indexOf.get(id) ?? -1) }));

  $effect(() => {
    if (!root) return;
    let raf = 0;
    const measure = () => {
      raf = 0;
      const box = scroller()?.getBoundingClientRect() ?? { top: 0, height: innerHeight };
      const top = Math.max(0, box.top - root.getBoundingClientRect().top);
      if (top !== view.top || box.height !== view.height) view = { top, height: box.height };
    };
    const later = () => (raf ||= requestAnimationFrame(measure));
    untrack(measure);
    // Scrolling does not bubble, but it can be captured, whoever scrolls.
    addEventListener('scroll', later, { capture: true, passive: true });
    addEventListener('resize', later);
    return () => {
      cancelAnimationFrame(raf);
      removeEventListener('scroll', later, { capture: true });
      removeEventListener('resize', later);
    };
  });

  /** What scrolls the tree: a part of the shell, or null for the window. */
  function scroller() {
    for (let el = root?.parentElement; el && el !== document.body; el = el.parentElement) if (/(auto|scroll)/.test(getComputedStyle(el).overflowY)) return el;
    return null;
  }

  /** Scroll as little as needed to show a row (it may not be in the document yet). */
  function bringIntoView(id) {
    const index = indexOf.get(id);
    if (index === undefined || !root) return;
    const box = scroller();
    const frame = box?.getBoundingClientRect() ?? { top: 60, bottom: innerHeight };
    const top = root.getBoundingClientRect().top + index * rowHeight;
    const by = top < frame.top ? top - frame.top - rowHeight : top + rowHeight > frame.bottom ? top + 2 * rowHeight - frame.bottom : 0;
    if (by) (box ?? window).scrollBy({ top: by });
  }

  // The open page shows in the tree: its branch opens and it scrolls into view.
  let revealed = null;
  $effect(() => {
    if (!currentId || !store.tree.byId.has(currentId) || revealed === currentId) return;
    revealed = currentId;
    untrack(() => store.reveal(currentId));
    tick().then(() => bringIntoView(currentId));
  });

  // ---- Focus ----
  export async function focusRow(id = stop) {
    if (!id) return;
    focusId = id;
    await tick();
    bringIntoView(id);
    document.getElementById(`${uid}-${id}`)?.focus({ preventScroll: true });
  }

  /** Focus a row that is about to go away: its neighbor takes it. */
  function neighborOf(id) {
    const at = indexOf.get(id);
    const depth = rows[at].depth;
    const next = rows.slice(at + 1).find((r) => r.depth <= depth);
    return (next ?? rows[at - 1])?.node.id ?? null;
  }
  // The same when someone else took it away, or its branch closed: then the
  // page above it does.
  let had = [];
  $effect.pre(() => {
    const before = had;
    had = rows;
    const id = document.activeElement?.closest?.('[role="treeitem"]')?.dataset.id;
    if (!id || indexOf.has(id) || !root?.contains(document.activeElement)) return;
    const at = before.findIndex((r) => r.node.id === id);
    const above = lineOf(store.tree, id).findLast((n) => indexOf.has(n.id))?.id;
    const near = [...before.slice(at + 1), ...before.slice(0, Math.max(at, 0)).reverse()].find((r) => indexOf.has(r.node.id))?.node.id;
    tick().then(() => (above || near ? focusRow(above ?? near) : giveFocus(root)));
  });

  // ---- Keyboard ----
  // Letters lead to the next page that starts with them, so a shortcut for the
  // open page never fires while another one has the focus.
  let typed = '';
  let typing = null;
  function goToTyped(letter, at) {
    clearTimeout(typing);
    typing = setTimeout(() => (typed = ''), 600);
    // The same letter again and again walks through all that start with it.
    typed = typed === letter ? letter : typed + letter;
    const from = typed.length > 1 ? at : at + 1;
    const next = [...rows.slice(from), ...rows.slice(0, from)].find((r) => r.node.title.toLocaleLowerCase().startsWith(typed));
    if (next) focusRow(next.node.id);
  }
  const LETTER = /^[\p{L}\p{N}]$/u;
  $effect(() => () => clearTimeout(typing));

  function onKey(e, row) {
    if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey) return;
    if (grab) return onGrabKey(e);
    if (LETTER.test(e.key) && !e.shiftKey) {
      e.preventDefault();
      e.stopPropagation();
      return goToTyped(e.key.toLocaleLowerCase(), indexOf.get(row.node.id));
    }
    const { node } = row;
    const at = indexOf.get(node.id);
    const act = {
      ArrowDown: () => focusRow(rows[at + 1]?.node.id ?? node.id),
      ArrowUp: () => focusRow(rows[at - 1]?.node.id ?? node.id),
      ArrowRight: () => (row.parent && !row.expanded ? store.toggle(node.id, true) : row.expanded && focusRow(rows[at + 1].node.id)),
      ArrowLeft: () => (row.expanded ? store.toggle(node.id, false) : node.parent_id && focusRow(node.parent_id)),
      Home: () => focusRow(rows[0].node.id),
      End: () => focusRow(rows.at(-1).node.id),
      Enter: () => navigate(hrefOf(node)),
      ' ': () => pickUp(node),
      F2: () => startRename(node),
      Delete: () => canEdit && trash(node),
    }[e.key];
    if (!act) return;
    e.preventDefault();
    e.stopPropagation();
    act();
  }

  function pickUp(node) {
    if (!canEdit) return;
    grab = { id: node.id, place: placeOf(store.tree, node.id) };
    spoken = `${node.title} picked up. ${describePlace(store.tree, node.id, grab.place)}. Up and down arrows move it, right puts it inside the page above, left takes it out. Space drops it, Escape puts it back.`;
  }
  const STEPS = { ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Home: 'home', End: 'end' };
  async function onGrabKey(e) {
    if (e.key === 'Tab') return putBack();
    const { id, place } = grab;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') return letGo();
    if (e.key === ' ' || e.key === 'Enter') {
      spoken = `Dropped. ${describePlace(store.tree, id, place)}`;
      const moving = store.move(id, place);
      grab = null;
      focusRow(id);
      return moving;
    }
    if (!STEPS[e.key]) return;
    const next = step(store.tree, id, place, STEPS[e.key]);
    grab = { id, place: next };
    spoken = describePlace(store.tree, id, next);
    focusRow(id);
  }
  function putBack() {
    grab = null;
    spoken = 'Back where it was.';
  }
  function letGo() {
    const { id } = grab;
    putBack();
    focusRow(id);
  }
  /** A click or a shortcut led elsewhere: nobody carries a page any more. */
  function onLeave() {
    // Placing the row again takes the focus for a moment.
    setTimeout(() => grab && document.hasFocus() && document.activeElement?.closest?.('[role="treeitem"]')?.dataset.id !== grab.id && putBack());
  }

  // ---- Changes ----
  /** @type {HTMLInputElement} */ let input = $state();
  async function startRename(node) {
    if (!canEdit) return;
    draft = node.title;
    renaming = node.id;
    await tick();
    input?.focus();
    input?.select();
  }
  function endRename(save, focus = true) {
    const id = renaming;
    if (!id) return;
    renaming = null;
    if (save) store.rename(id, draft);
    if (focus) focusRow(id);
  }
  function onRenameKey(e) {
    if (e.isComposing || (e.key !== 'Enter' && e.key !== 'Escape')) return;
    e.preventDefault();
    e.stopPropagation();
    endRename(e.key === 'Enter');
  }
  function trash(node) {
    const next = neighborOf(node.id);
    store.trash(node.id);
    focusRow(next);
  }

  // ---- Dragging ----
  let opener = null;
  let openerFor = '';
  function hoverOpen(id) {
    if (id === openerFor) return;
    clearTimeout(opener);
    openerFor = id;
    // Resting on a closed branch opens it.
    if (id && shown.below.has(id) && !store.expanded.has(id)) opener = setTimeout(() => store.toggle(id, true), 600);
  }
  const EDGE_PAD = 26; // the toggle before a title
  const pointer = createPointerDrag({
    enabled: () => canEdit && !renaming && !grab,
    item: (target) => (target.closest('button, input, [popover]') ? null : target.closest('[role="treeitem"]')),
    begin: (el, { x, y }) => {
      drag = { id: el.dataset.id, x, y, target: null };
      return true;
    },
    over: (x, y) => {
      const box = root.getBoundingClientRect();
      const at = (y - box.top) / rowHeight;
      const outside = x < box.left - 40 || x > box.right + 40;
      const row = Math.max(0, Math.min(rows.length - 1, Math.floor(at)));
      const part = at < 0 ? 0 : at >= rows.length ? 1 : at - row;
      const target = outside ? null : dropAt(store.tree, rows, drag.id, { row, part, depth: depthAt(x - box.left - EDGE_PAD, !outline) });
      drag = { ...drag, x, y, target };
      hoverOpen(target?.inside ?? '');
    },
    drop: () => {
      const { id, target } = drag;
      stopDrag();
      if (target) store.move(id, target.place);
    },
    cancel: stopDrag,
    scrollables: (x, y) => scrollablesAt(x, y, scroller() ?? document.scrollingElement),
  });
  function stopDrag() {
    hoverOpen('');
    drag = null;
  }
  $effect(() => () => pointer.destroy());
  /** The button is still down after Escape; the click it ends in is none. */
  let givenUp = false;
  // Escape gives up a drag.
  $effect(() => {
    if (!drag) return;
    const onEsc = (e) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      pointer.destroy();
      stopDrag();
      givenUp = true;
    };
    addEventListener('keydown', onEsc, true);
    return () => removeEventListener('keydown', onEsc, true);
  });

  /** A click anywhere on the row opens the page; the title is a real link (new tab, copy address). */
  function onClick(e, node) {
    if (pointer.swallowClick() || givenUp) {
      givenUp = false;
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    focusId = node.id;
    if (!e.target.closest('a, button, input, [popover]')) navigate(hrefOf(node));
  }

  const menuOf = (node) => pageMenu(home, node, { href: hrefOf(node), rename: () => startRename(node), trash: () => trash(node) });
</script>

<div class="visually-hidden" aria-live="assertive">{spoken}</div>

<div
  bind:this={root}
  class="tree"
  class:outline
  class:dragging={drag}
  role="tree"
  tabindex="-1"
  aria-label={label}
  style:height="{windowed.height}px"
  style:--row="{rowHeight}px"
  onfocusout={onLeave}
  onpointerdown={(e) => ((givenUp = false), pointer.pointerdown(e))}
  onpointerleave={() => (hovered = null)}
>
  {#each windowed.indices as i (rows[i].node.id)}
    {@const row = rows[i]}
    {@const node = row.node}
    {@const active = stop === node.id}
    <div
      id="{uid}-{node.id}"
      class="row"
      class:current={node.id === currentId}
      class:inside={drag?.target?.inside === node.id}
      class:grabbed={grab?.id === node.id}
      class:moving={drag?.id === node.id}
      role="treeitem"
      data-id={node.id}
      tabindex={active ? 0 : -1}
      aria-level={row.depth}
      aria-posinset={row.position}
      aria-setsize={row.size}
      aria-expanded={row.parent ? row.expanded : undefined}
      aria-selected={node.id === currentId}
      aria-current={node.id === currentId ? 'page' : undefined}
      aria-label={outline ? `${node.title}, ${relativeTime(node.updated_at)}` : node.title}
      style:top="{i * rowHeight}px"
      style:--indent="{indentOf(row.depth, !outline)}px"
      onkeydown={(e) => onKey(e, row)}
      onclick={(e) => onClick(e, node)}
      onfocus={() => (focusId = node.id)}
      onpointerenter={() => (hovered = node.id)}
    >
      {#if row.parent}
        <button type="button" class="toggle" class:open={row.expanded} tabindex="-1" aria-hidden="true" onclick={() => store.toggle(node.id)}><Icon name="chevron-right" size={14} /></button>
      {:else}
        <span class="toggle leaf" aria-hidden="true"></span>
      {/if}
      {#if renaming === node.id}
        <input bind:this={input} bind:value={draft} class="rename" dir="auto" maxlength="255" aria-label="New title of {node.title}" onkeydown={onRenameKey} onblur={() => endRename(true, false)} />
      {:else}
        <a class="title" href={hrefOf(node)} tabindex="-1" dir="auto" draggable="false" {@attach tooltip(node.title, { placement: outline ? 'top-start' : 'right', whenCut: true })}>{node.title}</a>
        {#if outline}<time class="when" datetime={node.updated_at}>{relativeTime(node.updated_at)}</time>{/if}
        {#if active || hovered === node.id || outline}
          <span class="tools" class:shown={hovered === node.id}>
            {#if canEdit}
              <IconButton icon="plus" size="sm" class="page-inside" label="New page inside {node.title}" tabindex={active ? 0 : -1} onclick={() => newPage(home, { parent: node })} />
            {/if}
            <Menu label="Actions for {node.title}" items={menuOf(node)} triggerClass="page-more" tabindex={active ? 0 : -1}>
              {#snippet trigger()}<Icon name="more" size={16} />{/snippet}
            </Menu>
          </span>
        {/if}
      {/if}
    </div>
  {/each}
  {#if drag?.target?.line}
    <div class="drop-line" style:top="{drag.target.line.row * rowHeight}px" style:left="{indentOf(drag.target.line.depth, !outline) + EDGE_PAD - 4}px"></div>
  {/if}
</div>

{#if drag}
  <div class="ghost" style:left="{drag.x + 12}px" style:top="{drag.y + 8}px" aria-hidden="true">
    <Icon name="page" size={14} />{store.tree.byId.get(drag.id)?.title}
  </div>
{/if}

<style>
  .tree {
    position: relative;
    outline: none;
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
    display: flex;
    align-items: center;
    height: calc(var(--row) - 1px);
    padding: 0 var(--space-1) 0 var(--indent);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    font-size: var(--text-sm);
    cursor: pointer;
    -webkit-touch-callout: none;
  }
  .outline .row {
    padding-right: var(--space-2);
    font-size: var(--text-md);
  }
  .row:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .row:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .row.current {
    background: var(--surface-3);
    color: var(--text);
    font-weight: var(--weight-medium);
  }
  .row.inside {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .row.grabbed {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    box-shadow: var(--shadow-2);
    z-index: 1;
  }
  .row.moving {
    opacity: 0.45;
  }
  .toggle {
    flex: none;
    display: grid;
    place-items: center;
    width: 24px;
    height: 100%;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-faint);
    cursor: pointer;
  }
  .toggle:hover {
    color: var(--text);
  }
  .toggle :global(.icon) {
    transition: rotate var(--dur-2) var(--ease-out);
  }
  .toggle.open :global(.icon) {
    rotate: 90deg;
  }
  /* A page without pages below it: a quiet mark keeps the titles in line. */
  .leaf::before {
    content: '';
    width: 4px;
    height: 4px;
    border-radius: 50%;
    background: var(--border-strong);
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: inherit;
    text-align: left;
    text-decoration: none;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .outline .title {
    color: var(--text);
  }
  .rename {
    flex: 1;
    min-width: 0;
    height: calc(var(--row) - 6px);
    padding: 0 var(--space-1-5);
    border: 1px solid var(--accent);
    border-radius: var(--radius-xs);
    background: var(--surface);
    color: var(--text);
    font: inherit;
  }
  .when {
    flex: none;
    margin-left: var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  /* The tools take the end of the row, over the title rather than pushing it. */
  .tools {
    display: flex;
    align-items: center;
    flex: none;
    opacity: 0;
  }
  .tree:not(.outline) .tools {
    position: absolute;
    right: 0;
  }
  /* In the outline they take the place of the date. */
  .outline .tools {
    position: absolute;
    right: var(--space-1);
  }
  .outline .row:has(.tools:is(.shown, :focus-within)) .when,
  .outline .row:has(:global([aria-expanded='true'][aria-haspopup])) .when {
    visibility: hidden;
  }
  .tree .tools.shown,
  .tree .tools:focus-within,
  .tree .tools:has(:global([aria-expanded='true'])) {
    position: static;
    opacity: 1;
  }
  .tools :global(.page-more) {
    display: grid;
    place-items: center;
    width: var(--control-sm);
    height: var(--control-sm);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
  }
  .tools :global(.page-more:hover) {
    background: var(--surface-3);
    color: var(--text);
  }
  @media (hover: none), (max-width: 560px) {
    .outline .when {
      display: none;
    }
    .tree.outline .tools {
      position: static;
      opacity: 1;
    }
    /* One button a finger can hit; what the other does is in its menu. */
    .tree .tools :global(.page-inside) {
      display: none;
    }
    .tree.outline .tools :global(.page-more) {
      width: 44px;
      height: 40px;
      margin-right: calc(-1 * var(--space-2));
    }
  }
  .dragging .row:hover:not(.inside) {
    background: none;
  }
  .drop-line {
    position: absolute;
    right: var(--space-1);
    height: 2px;
    margin-top: -1.5px;
    border-radius: 1px;
    background: var(--accent);
    pointer-events: none;
  }
  .drop-line::before {
    content: '';
    position: absolute;
    left: -6px;
    top: -3px;
    width: 8px;
    height: 8px;
    border: 2px solid var(--accent);
    border-radius: 50%;
    background: var(--surface);
  }
  .ghost {
    position: fixed;
    z-index: var(--z-popover);
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    max-width: 260px;
    padding: var(--space-1-5) var(--space-3);
    overflow: hidden;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-3);
    box-shadow: var(--shadow-3);
    color: var(--text);
    font-size: var(--text-sm);
    text-overflow: ellipsis;
    white-space: nowrap;
    pointer-events: none;
  }
</style>
