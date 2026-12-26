<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Select some of a page as it reads: an issue about it is one click away,
  // with a link back. Its key goes into the page only if you say so.
  import { tick } from 'svelte';
  import Button from '../components/Button.svelte';
  import IconButton from '../components/IconButton.svelte';
  import { api } from '../lib/api.js';
  import { linkTo, quote } from '../lib/asMarkdown.js';
  import { pickCreateProject } from '../lib/home.js';
  import { insertKeys } from '../lib/pages/insertKey.js';
  import { canCreateIssues } from '../lib/projects.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { issueUi, openCreateIssue } from '../state/issueUi.svelte.js';
  import { failToast } from '../state/issues.svelte.js';
  import { projects } from '../state/projects.svelte.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { saved } from '../state/toasts.svelte.js';
  import { endOf, linesOf, markdownOf, summaryOf } from './selection.js';

  /** `element`: the text as it reads.
   * @type {{ open: import('../state/openPage.svelte.js').OpenPage, canEdit: boolean, element: () => HTMLElement | undefined }} */
  let { open, canEdit, element } = $props();

  /** What is selected, and where the button stands. @type {{ range: Range, top: number, left: number } | null} */
  let chosen = $state.raw(null);
  /** Issues made from it that the page could name. @type {{ keys: string[], place: { text: string, end: number }, range: Range, top: number } | null} */
  let made = $state.raw(null);
  let busy = $state(false);
  /** @type {HTMLElement} */ let layer;
  /** @type {HTMLElement} */ let offer = $state();

  const project = $derived(pickCreateProject({ requested: open.page?.project.key, last: issueUi.lastProject, creatable: projects.items.filter(canCreateIssues) }));
  const can = $derived(!!project && !writesPaused());
  const WIDTH = 150;

  let pressed = false;
  let timer = null;
  function look() {
    clearTimeout(timer);
    // While the mouse still selects, nothing gets in its way.
    if (!pressed) timer = setTimeout(choose, 120);
  }
  $effect(() => () => clearTimeout(timer));
  function choose() {
    const selection = getSelection();
    const root = element();
    const range = selection?.rangeCount && !selection.isCollapsed ? selection.getRangeAt(0) : null;
    if (!range || !root?.contains(range.commonAncestorContainer) || !selection.toString().trim()) {
      // The palette takes the focus, and in some browsers the selection.
      if (!document.activeElement?.closest('dialog, [role="dialog"]')) chosen = null;
      return;
    }
    chosen = { range: range.cloneRange(), ...below(range) };
  }
  /** Under the end of the selected text. */
  function below(range) {
    const box = layer.parentElement.getBoundingClientRect();
    const last = [...range.getClientRects()].at(-1) ?? range.getBoundingClientRect();
    return { top: last.bottom - box.top + 8, left: Math.max(0, Math.min(last.right - box.left - WIDTH / 2, box.width - WIDTH)) };
  }
  /** The lines break elsewhere now. */
  function resized() {
    if (chosen) chosen = { ...chosen, ...below(chosen.range) };
    // Its text may have been rendered again: then it stays.
    if (made && !made.range.collapsed && made.range.startContainer.isConnected) made = { ...made, ...below(made.range) };
  }

  function create() {
    const { range, top } = chosen;
    const { page } = open;
    const lines = linesOf(range.cloneContents());
    const place = endOf(element(), range);
    chosen = null;
    made = null;
    openCreateIssue({
      projectKey: project,
      summary: summaryOf(lines),
      description: `${quote(markdownOf(lines))}\n\nFrom ${linkTo(page.title, `/p/${page.short_id}`)}\n`,
      oncreated(issue) {
        if (!canEdit || open.page?.id !== page.id) return;
        made = { keys: [...(made?.keys ?? []), issue.key], place, range, top };
      },
    });
  }

  // Once the dialog is gone, this is what to decide.
  $effect(() => {
    if (!made) return;
    const wait = setInterval(() => {
      if (document.querySelector('dialog[open]')) return;
      clearInterval(wait);
      offer?.focus({ preventScroll: true });
    }, 60);
    return () => clearInterval(wait);
  });

  async function add() {
    const { keys, place } = made;
    const { id } = open.page;
    const save = (body) => api.patch(`/pages/${id}`, body);
    busy = true;
    try {
      let from = open.page;
      let next;
      let to;
      for (let left = 3; !next; left--) {
        to = insertKeys(from.body, place, keys);
        try {
          next = await save({ version: from.version, body: to.body });
        } catch (e) {
          // Someone else changed it: the same into their text.
          if (e?.status !== 409 || !e.problem?.current || !left) throw e;
          from = e.problem.current;
        }
      }
      const { body } = from;
      if (open.page?.id === id) open.adopt(next);
      made = null;
      const undo = async () => {
        const back = await save({ version: next.version, body });
        if (open.page?.id === id) open.adopt(back);
      };
      saved(keys.join(', '), { verb: to.there ? 'added to the page' : 'added at the end of the page', undo });
      await tick();
      document.getElementById('page-title')?.focus({ preventScroll: true });
    } catch (e) {
      failToast("The page wasn't changed", e, add);
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    if (!chosen || !can) return;
    return registerCommands([{ id: 'page-ticket', title: 'Create issue from the selected text', group: 'Open page', icon: 'ticket', keywords: 'ticket new selection quote', run: create }]);
  });
</script>

<svelte:document onselectionchange={look} />
<svelte:window
  onresize={resized}
  onpointerdown={(e) => (pressed = e.pointerType !== 'touch' && !layer.contains(e.target))}
  onpointerup={() => ((pressed = false), look())}
  onpointercancel={() => (pressed = false)}
/>

<div class="layer" bind:this={layer}>
  {#if made && canEdit}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (focused once, when the dialog is gone) -->
    <div class="offer" bind:this={offer} role="group" aria-label="{made.keys.join(', ')} created. Add it to this page?" tabindex="-1" style:top="{made.top}px" onkeydown={(e) => e.key === 'Escape' && !busy && (e.stopPropagation(), (made = null), document.getElementById('page-title')?.focus({ preventScroll: true }))}>
      <span>Add <span class="mono">{made.keys.join(', ')}</span> to this page, after the text you selected?</span>
      <span class="buttons">
        <Button size="sm" variant="primary" loading={busy} disabled={writesPaused()} onclick={add}>Add</Button>
        <IconButton size="sm" icon="x" label="Leave the page as it is" onclick={() => (made = null)} />
      </span>
    </div>
  {:else if chosen && can}
    <div class="start" style:top="{chosen.top}px" style:left="{chosen.left}px">
      <!-- mousedown would take the selection -->
      <Button size="sm" icon="ticket" onmousedown={(e) => e.preventDefault()} onclick={create}>Create issue</Button>
    </div>
  {/if}
</div>

<style>
  .start,
  .offer {
    position: absolute;
    z-index: 3;
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3);
  }
  .offer {
    left: 0;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    max-width: 100%;
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-3);
    border: 1px solid var(--border-strong);
    background: var(--overlay);
    font-size: var(--text-sm);
  }
  .offer:focus {
    outline: none;
  }
  .buttons {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-1);
  }
  @media print {
    .layer {
      display: none;
    }
  }
</style>
