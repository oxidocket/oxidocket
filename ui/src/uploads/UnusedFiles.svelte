<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The files of a project that no text uses, with a way to delete them.
  // Only who uploaded a file may know its name.
  import { tick } from 'svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import { api } from '../lib/api.js';
  import { contentUrl, sizeText } from '../lib/attachments.js';
  import { openFile } from '../links/openFile.js';
  import { relativeTime } from '../lib/format.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { errorText, failToast } from '../state/issues.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { saved, toast } from '../state/toasts.svelte.js';

  /** `project`: key or id. `own`: only yours. `title`: shown above files, if there are any.
   * `onloaded`: how many there are, each time that is known; null if it cannot be. `ondeleted`: one is gone.
   * @type {{ project: string, own?: boolean, title?: string, empty?: string, onloaded?: (count: number | null) => void, ondeleted?: () => void }} */
  let { project, own = false, title = '', empty = '', onloaded, ondeleted } = $props();

  let files = $state.raw(/** @type {any[] | null} */ (null));
  let names = $state({});
  let problem = $state('');
  /** @type {string[]} */ let deleting = $state([]);
  /** @type {HTMLElement} */ let box = $state();

  const isMine = (file) => file.uploaded_by?.id === session.user?.id;
  const uploader = (file) => file.uploaded_by?.display_name || file.uploaded_by?.username || 'someone who left';

  async function load() {
    const asked = project;
    problem = '';
    try {
      const all = await api.list(`/projects/${encodeURIComponent(asked)}/attachments/unused`);
      if (asked !== project) return;
      files = own ? all.filter(isMine) : all;
      onloaded?.(files.length);
      for (const { id } of files.filter(isMine)) api.get(`/attachments/${id}`).then((f) => (names[id] = f), () => {});
    } catch (e) {
      problem = errorText(e);
      onloaded?.(null);
    }
  }
  $effect(() => {
    void project;
    files = null;
    load();
  });

  const nameOf = (file) => names[file.id]?.name ?? (isMine(file) ? 'Your file' : `A file of ${uploader(file)}`);

  async function remove(file) {
    const name = nameOf(file);
    const yes = await confirmAction({ title: 'Delete this file?', body: `${name} will be gone for good.`, confirmLabel: 'Delete', danger: true });
    if (!yes) return;
    deleting = [...deleting, file.id];
    try {
      await api.delete(`/attachments/${file.id}?unused_only=true`);
      saved(name, { verb: 'deleted' });
      drop(file);
    } catch (e) {
      if (e?.status === 404) drop(file);
      else if (e?.problem?.type === 'attachment_in_use') {
        toast.info(`${name} is used in a text now, so it stays.`);
        drop(file);
      } else failToast(`${name} wasn't deleted`, e);
    } finally {
      deleting = deleting.filter((id) => id !== file.id);
    }
  }
  async function drop(file) {
    const at = files.indexOf(file);
    files = files.filter((f) => f !== file);
    onloaded?.(files.length);
    ondeleted?.();
    await tick();
    const rest = box?.querySelectorAll('li .remove');
    (rest?.[Math.min(at, rest.length - 1)] ?? box)?.focus();
  }
</script>

<div bind:this={box} tabindex="-1" role="group" aria-label={title ? `Unused files in ${title}` : 'Unused files'}>
  {#if problem}
    <p class="problem" role="alert">{title ? `${title}: ` : ''}{problem} <Button size="sm" onclick={load}>Try again</Button></p>
  {:else if files?.length}
    {#if title}<h3>{title}</h3>{/if}
    <ul role="list">
      {#each files as file (file.id)}
        {@const known = names[file.id]}
        <li>
          {#if known?.inline}<img src={contentUrl(file.id)} alt="" loading="lazy" />{:else}<span class="icon"><Icon name="paperclip" size={18} /></span>{/if}
          <div class="what">
            {#if known}<a href={contentUrl(file.id)} onclick={(e) => (e.preventDefault(), openFile(file.id, known.name, { says: true }))}>{known.name}</a>{:else}<span class="name">{nameOf(file)}</span>{/if}
            <p>
              {sizeText(file.size_bytes)}, added {relativeTime(file.created_at)}
            </p>
          </div>
          <Button class="remove" size="sm" aria-label="Delete {nameOf(file)}" loading={deleting.includes(file.id)} disabled={writesPaused()} onclick={() => remove(file)}>Delete</Button>
        </li>
      {/each}
    </ul>
  {:else if files && empty}
    <p class="none">{empty}</p>
  {:else if !files && !title}
    <p class="none" role="status">Loading…</p>
  {/if}
</div>

<style>
  div:focus {
    outline: none;
  }
  h3 {
    margin: var(--space-4) 0 var(--space-1);
    font-size: var(--text-md);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2-5) 0;
    border-top: 1px solid var(--border);
  }
  img,
  .icon {
    flex: none;
    width: 40px;
    height: 40px;
    border-radius: var(--radius-sm);
    object-fit: cover;
  }
  .icon {
    display: grid;
    place-items: center;
    background: var(--surface-2);
    color: var(--text-muted);
  }
  .what {
    flex: 1;
    min-width: 0;
  }
  a,
  .name {
    display: block;
    overflow: hidden;
    font-weight: var(--weight-medium);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  p {
    margin: 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .problem {
    color: var(--danger);
  }
</style>
