<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Edit a board's columns in one go: rename, reorder, add, remove, map
  // statuses (each status shows in one column at most) and set WIP limits.
  // Saved with `If-Match` on the board version: if someone else saved
  // meanwhile, nothing is overwritten unless you choose to.
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Menu from '../components/Menu.svelte';
  import { api } from '../lib/api.js';
  import { addColumn, columnErrors, isDirty, layoutOf, mapStatus, moveColumn, removeColumn, toPayload, unmapped, updateColumn, validate } from '../lib/board/columns.js';
  import { safeColor } from '../lib/format.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { errorText } from '../state/issues.svelte.js';
  import Prose from '../search/Prose.svelte';
  import { toast } from '../state/toasts.svelte.js';
  import { live } from '../state/live.svelte.js';
  import { session } from '../state/session.svelte.js';

  /** @type {{ board: any, statuses: any[], meta: any, onsaved: (board: any) => void, dirty?: boolean }} */
  let { board, statuses, meta, onsaved, dirty = $bindable(false) } = $props();

  // The version being edited, and the edits (a newer board replaces them only when unedited, below).
  // svelte-ignore state_referenced_locally
  let base = $state.raw(board);
  // svelte-ignore state_referenced_locally
  let layout = $state.raw(layoutOf(board));
  let saving = $state(false);
  let serverErrors = $state.raw({});
  /** Someone saved the columns while you edited: their board, and who it was. */
  let theirs = $state.raw(null);
  let theirsBy = $state('');
  /** The server refused the layout for another reason (e.g. a hard limit on a viewer-dependent query). */
  let refused = $state('');

  // Tell an editor at once when someone else saves this board's columns.
  $effect(() => {
    const pid = meta.project?.id;
    if (!pid) return;
    return live.subscribe([`project:${pid}`], async (ev) => {
      const d = ev.data ?? {};
      if (ev.kind !== 'board.updated' || d.id !== board.id || !d.fields?.includes('columns') || d.actor_id === session.user?.id || !dirty) return;
      const b = await api.get(`/boards/${board.id}`).catch(() => null);
      if (b && b.version !== base.version) {
        theirs = b;
        const u = meta.user(d.actor_id);
        theirsBy = u ? u.display_name || u.username : '';
      }
    });
  });

  // A newer board from outside (live update) replaces an unedited layout.
  $effect(() => {
    if (board.version !== base.version && !isDirty(layout, base)) {
      base = board;
      layout = layoutOf(board);
    }
  });

  const local = $derived(validate(layout));
  const errors = $derived({ ...columnErrors(serverErrors), ...local });
  $effect(() => {
    dirty = isDirty(layout, base);
  });
  const status = (id) => statuses.find((s) => s.id === id) ?? { id, name: 'Unknown status' };
  const dotColor = (id) => {
    const known = statuses.find((s) => s.id === id);
    return known ? safeColor(known.color, id) : 'var(--text-faint)';
  };
  const loose = $derived(unmapped(layout, statuses));
  const set = (i, patch) => ((layout = updateColumn(layout, i, patch)), (serverErrors = {}));
  const num = (v) => (v === '' || v == null || Number.isNaN(Number(v)) ? null : Math.trunc(Number(v)));

  async function remove(i) {
    const c = layout[i];
    if (c.status_ids.length) {
      const names = c.status_ids.map((s) => status(s).name).join(', ');
      const yes = await confirmAction({ title: `Remove ${c.name || 'this column'}?`, body: `Issues in ${names} will no longer show on this board until you map ${c.status_ids.length === 1 ? 'that status' : 'those statuses'} to another column.`, confirmLabel: 'Remove column', danger: true });
      if (!yes) return;
    }
    layout = removeColumn(layout, i);
  }

  async function save(version = base.version) {
    if (Object.keys(local).length) return;
    saving = true;
    serverErrors = {};
    refused = '';
    try {
      const saved = await api.put(`/boards/${board.id}/columns`, toPayload(layout), { headers: { 'If-Match': `"${version}"` } });
      base = saved;
      layout = layoutOf(saved);
      theirs = null;
      toast.success('Columns saved');
      onsaved(saved);
    } catch (e) {
      const detail = e.problem?.detail ?? '';
      if (e.status === 409 && /the board changed/.test(detail)) {
        theirs = await api.get(`/boards/${board.id}`).catch(() => null);
        theirsBy = '';
      } else if (e.status === 409) {
        refused = detail || errorText(e);
      } else if (e.fieldErrors) serverErrors = e.fieldErrors;
      else toast.error(`The columns weren't saved: ${errorText(e)}`);
    } finally {
      saving = false;
    }
  }

  function useTheirs() {
    base = theirs;
    layout = layoutOf(theirs);
    theirs = null;
  }
  // "In Review · now in Doing": adding it here moves it.
  const statusOption = (s) => {
    const where = layout.find((x) => x.status_ids.includes(s.id))?.name;
    return where ? `${s.name} · now in ${where}` : s.name;
  };
  const wipLabel = (c) => (c.max_wip == null ? 'No limit' : `${c.enforce === 'hard' ? 'Blocks' : 'Warns'} above ${c.max_wip}`);
</script>

<section class="editor" aria-labelledby="columns-title">
  <div class="head">
    <div>
      <h2 id="columns-title">Columns</h2>
      <p class="lede">Each column shows one or more statuses. A WIP limit warns when a column gets too full (soft) or stops more work coming in (hard; admins can override).</p>
    </div>
    <Button icon="plus" onclick={() => (layout = addColumn(layout))}>Add column</Button>
  </div>

  {#if theirs}
    <div class="conflict" role="alert">
      <Icon name="alert" size={16} />
      <span>{theirsBy || 'Someone else'} changed this board's columns while you were editing.</span>
      <Button size="sm" variant="ghost" onclick={useTheirs}>Use their version</Button>
      <Button size="sm" onclick={() => save(theirs.version)}>Save mine over theirs</Button>
    </div>
  {/if}
  {#if errors.columns}<p class="error" role="alert">{errors.columns[0]}</p>{/if}
  {#if refused}<p class="refused" role="alert"><Icon name="alert" size={14} /><span><Prose text={refused} capital /></span></p>{/if}

  <ol class="columns">
    {#each layout as c, i (c.key)}
      {@const e = errors[i] ?? {}}
      <li class="col" class:invalid={Object.keys(e).length}>
        <div class="col-top">
          <span class="n" aria-hidden="true">{i + 1}</span>
          <label class="visually-hidden" for="col-name-{c.key}">Column {i + 1} name</label>
          <input id="col-name-{c.key}" class="name" value={c.name} maxlength="60" aria-invalid={!!e.name} oninput={(ev) => set(i, { name: ev.currentTarget.value })} />
          <IconButton icon="chevron-left" size="sm" label="Move {c.name} left" disabled={i === 0} onclick={() => (layout = moveColumn(layout, i, -1))} />
          <IconButton icon="chevron-right" size="sm" label="Move {c.name} right" disabled={i === layout.length - 1} onclick={() => (layout = moveColumn(layout, i, 1))} />
          <IconButton icon="trash" size="sm" label="Remove {c.name}" onclick={() => remove(i)} />
        </div>
        {#if e.name}<p class="field-error">{e.name}</p>{/if}

        <div class="statuses" aria-label="Statuses in {c.name}">
          {#each c.status_ids as s (s)}
            <span class="status"><span class="dot" style:background={dotColor(s)}></span>{status(s).name}<button type="button" class="x" aria-label="Remove {status(s).name} from {c.name}" onclick={() => (layout = mapStatus(layout, s, null))}><Icon name="x" size={11} /></button></span>
          {/each}
          <Menu
            items={statuses.length ? statuses.filter((s) => !c.status_ids.includes(s.id)).map((s) => ({ label: statusOption(s), onSelect: () => (layout = mapStatus(layout, s.id, c.key)) })) : [{ heading: 'No statuses' }]}
            label="Add a status to {c.name}"
            placement="bottom-start"
            triggerClass="add-status"
          >
            {#snippet trigger()}<Icon name="plus" size={12} />Status{/snippet}
          </Menu>
        </div>
        {#if e.status_ids}<p class="field-error">{e.status_ids}</p>{/if}
        {#if !c.status_ids.length}<p class="hint">No statuses: this column stays empty.</p>{/if}

        <fieldset class="wip">
          <legend>WIP limit <span class="muted">· {wipLabel(c)}</span></legend>
          <label>Min <input type="number" min="0" max="10000" inputmode="numeric" value={c.min_wip ?? ''} aria-invalid={!!e.min_wip} oninput={(ev) => set(i, { min_wip: num(ev.currentTarget.value) })} /></label>
          <label>Max <input type="number" min="1" max="10000" inputmode="numeric" value={c.max_wip ?? ''} aria-invalid={!!e.max_wip} oninput={(ev) => set(i, { max_wip: num(ev.currentTarget.value) })} /></label>
          <div class="enforce" role="radiogroup" aria-label="When {c.name} is over its limit">
            <button type="button" role="radio" aria-checked={c.enforce === 'soft'} disabled={c.max_wip == null} onclick={() => set(i, { enforce: 'soft' })}>Soft</button>
            <button type="button" role="radio" aria-checked={c.enforce === 'hard'} disabled={c.max_wip == null} onclick={() => set(i, { enforce: 'hard' })}>Hard</button>
          </div>
        </fieldset>
        {#if e.min_wip}<p class="field-error">{e.min_wip}</p>{/if}
        {#if e.max_wip}<p class="field-error">{e.max_wip}</p>{/if}
      </li>
    {/each}
  </ol>

  {#if loose.length}
    <div class="loose">
      <Icon name="eye-off" size={14} />
      <span>Not on this board:</span>
      {#each loose as s (s.id)}
        <Menu items={layout.map((c) => ({ label: `Show in ${c.name || 'untitled column'}`, onSelect: () => (layout = mapStatus(layout, s.id, c.key)) }))} label="Show {s.name} in a column" placement="bottom-start" triggerClass="loose-status">
          {#snippet trigger()}<span class="dot" style:background={dotColor(s.id)}></span>{s.name}<Icon name="chevron-down" size={11} />{/snippet}
        </Menu>
      {/each}
    </div>
  {/if}

  <div class="actions">
    <Button variant="primary" loading={saving} disabled={!dirty || Object.keys(local).length > 0} onclick={() => save()}>Save columns</Button>
    {#if dirty}<Button variant="ghost" onclick={() => ((layout = layoutOf(base)), (serverErrors = {}))}>Discard changes</Button>{/if}
  </div>
</section>

<style>
  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-4);
    margin-bottom: var(--space-3);
  }
  h2 {
    margin: 0;
    font-size: var(--text-lg);
  }
  .lede {
    margin: var(--space-1) 0 0;
    max-width: 70ch;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .conflict {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--warn);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    font-size: var(--text-sm);
  }
  .conflict span {
    flex: 1;
  }
  .refused {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0 0 var(--space-3);
    color: var(--danger);
    font-size: var(--text-sm);
  }
  .columns {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(250px, 1fr);
    gap: var(--space-3);
    margin: 0;
    padding: 0 0 var(--space-2);
    overflow-x: auto;
    list-style: none;
  }
  .col {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    align-content: start;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  .col.invalid {
    border-color: var(--danger);
  }
  .col-top {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .n {
    display: grid;
    place-items: center;
    flex: none;
    width: 20px;
    height: 20px;
    margin-right: var(--space-1);
    border-radius: 50%;
    background: var(--surface-3);
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .name {
    flex: 1;
    width: 100%;
    min-width: 0;
    height: var(--control-sm);
    padding: 0 var(--space-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-weight: var(--weight-semibold);
  }
  .name:focus,
  .wip input:focus {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--focus);
  }
  [aria-invalid='true'] {
    border-color: var(--danger);
  }
  .statuses {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .status,
  .editor :global(.loose-status) {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 4px 2px 8px;
    border-radius: var(--radius-full);
    background: var(--surface-2);
    font-size: var(--text-xs);
  }
  .editor :global(.loose-status) {
    padding-right: 8px;
    border: 1px dashed var(--border-strong);
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
  }
  .x {
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border: 0;
    border-radius: 50%;
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .x:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .editor :global(.add-status) {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 2px 8px;
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-full);
    background: none;
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .hint,
  .muted {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .hint {
    margin: 0;
  }
  .wip {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin: var(--space-1) 0 0;
    padding: var(--space-2) 0 0;
    border: 0;
    border-top: 1px solid var(--border);
  }
  .wip legend {
    float: left;
    width: 100%;
    margin-bottom: var(--space-1);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
  .wip label {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .wip input {
    width: 54px;
    height: 26px;
    padding: 0 6px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
  }
  .enforce {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
  }
  .enforce button {
    padding: 1px 8px;
    border: 0;
    border-radius: 3px;
    background: none;
    color: var(--text-muted);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .enforce button[aria-checked='true'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .enforce button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .field-error,
  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-xs);
  }
  .loose {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    margin-top: var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
</style>
