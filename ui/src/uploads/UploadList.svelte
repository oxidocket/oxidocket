<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Below the text of an editor: the files that are not there yet, or that
  // need a decision. It is there in both modes, and the way to them by keyboard.
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import { sizeText } from '../lib/attachments.js';

  /** `hold`: saving was asked for, and waits. `saveLabel`: what saving is called here.
   * @type {{ uploads: import('./uploads.svelte.js').Upload[], strangers: Array<{ id: string, name: string, elsewhere: boolean }>, hold: boolean, saveLabel: string,
   *          onshow?: (id: string) => void, onremove: (id: string) => void, onbring: (stranger: any) => void, onskip: () => void, onstay: () => void }} */
  let { uploads, strangers, hold, saveLabel, onshow, onremove, onbring, onskip, onstay } = $props();

  const missing = $derived(uploads.filter((u) => u.state !== 'done'));
  const busy = $derived(missing.filter((u) => u.isUnderWay));
  // What is below must not move under someone's pointer: a file that has
  // arrived leaves the list with the last one, and not in the middle of a click.
  let pressed = $state(false);
  const release = () => setTimeout(() => (pressed = false));
  /** @type {typeof uploads} */ let listed = [];
  const rows = $derived.by(() => (listed = uploads.filter((u) => u.state !== 'done' || u.about || ((busy.length || pressed) && listed.includes(u)))));
  const isNew = $derived(uploads.some((u) => u.state === 'done'));
  const files = (n) => (n === 1 ? '1 file' : `${n} files`);
  const spoken = $derived(busy.length ? `Uploading ${files(busy.length)}` : missing.length ? `${files(missing.length)} not uploaded` : isNew ? 'All files are uploaded' : '');

  /** Trying the same file again would not help. */
  const HOPELESS = ['empty', 'payload_too_large', 'not_an_image'];

  function aboutText({ file, about }) {
    if (!about) return 'Uploaded.';
    const { place, large } = about;
    const parts = [];
    if (large) parts.push(`${sizeText(file.size)}, kept as it is.`);
    if (place) parts.push('This photo says where it was taken, and everyone who can open it can read that.');
    return parts.join(' ');
  }
</script>

{#snippet title(id, name)}
  {#if onshow}<button type="button" class="name" title="Show in the text" onclick={() => onshow(id)}>{name}</button>{:else}<span class="name">{name}</span>{/if}
{/snippet}

<svelte:window onpointerdown={() => (pressed = true)} onpointerup={release} onpointercancel={release} />

<div class="visually-hidden" role="status">{spoken}</div>
{#if uploads.length || strangers.length || hold}
  <div class="uploads" role="group" aria-label="Files in this text">
    {#if rows.length || strangers.length}
      <ul role="list">
        {#each rows as u (u)}
          <li class:bad={u.state === 'failed'}>
            <span class="icon"><Icon name={u.state === 'failed' ? 'alert' : u.isImage ? 'image' : 'paperclip'} size={16} /></span>
            <div class="what">
              {@render title(u.id, u.name)}
              {#if u.isUnderWay}
                <progress value={u.progress} max="1" aria-label="Upload of {u.name}"></progress>
              {:else if u.state === 'failed'}
                <p>{u.problem.text}{#if u.problem.code === 'unused_quota_exceeded'}{' '}<a href="/settings/files" target="_blank">See your unused files</a>{/if}</p>
              {:else if u.state === 'canceled'}
                <p>Not uploaded.</p>
              {:else}
                <p>{aboutText(u)}</p>
              {/if}
            </div>
            <div class="do">
              {#if u.isUnderWay}
                <span class="percent">{u.state === 'running' ? `${Math.floor(u.progress * 100)}%` : 'Waiting'}</span>
                <Button size="sm" variant="ghost" aria-label="Cancel the upload of {u.name}" onclick={() => u.stop()}>Cancel</Button>
              {:else if u.state === 'done' && u.about}
                <Button size="sm" aria-label="{u.about.large ? 'Use a smaller copy' : 'Remove the place'} of {u.name}" onclick={() => u.useSmaller()}>{u.about.large ? 'Use a smaller copy' : 'Remove the place'}</Button>
                <Button size="sm" variant="ghost" aria-label="Keep {u.name} as it is" onclick={() => u.keepAsIs()}>Keep</Button>
              {:else if u.state !== 'done'}
                {#if u.kind === 'jpeg' && u.problem?.code === 'payload_too_large'}
                  <Button size="sm" onclick={() => u.useSmaller()}>Use a smaller copy</Button>
                {:else if !HOPELESS.includes(u.problem?.code)}
                  <Button size="sm" aria-label="Try to upload {u.name} again" onclick={() => u.start()}>Try again</Button>
                {/if}
                <Button size="sm" variant="ghost" aria-label="Remove {u.name} from the text" onclick={() => onremove(u.id)}>Remove</Button>
              {/if}
            </div>
          </li>
        {/each}
        {#each strangers as s (s.id)}
          <li class="bad">
            <span class="icon"><Icon name="alert" size={16} /></span>
            <div class="what">
              {@render title(s.id, s.name || 'A file')}
              <p>
                {s.elsewhere
                  ? 'This file belongs to another project, so it does not work here.'
                  : 'This file was deleted, or it belongs to a place you cannot see. If you have it, add it again.'}
              </p>
            </div>
            <div class="do">
              {#if s.elsewhere}<Button size="sm" onclick={() => onbring(s)}>Upload it here</Button>{/if}
              <Button size="sm" variant="ghost" aria-label="Remove {s.name || 'the file'} from the text" onclick={() => onremove(s.id)}>Remove</Button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if hold}
      <div class="hold" role="alert">
        <p>{busy.length ? `Not saved yet: waiting for ${files(busy.length)}.` : `Not saved yet: ${files(missing.length)} could not be uploaded.`}</p>
        <div class="do">
          <Button size="sm" onclick={onskip}>{saveLabel} without {missing.length === 1 ? 'it' : 'them'}</Button>
          <Button size="sm" variant="ghost" onclick={onstay}>Keep editing</Button>
        </div>
      </div>
    {:else if uploads.length}
      <p class="note"><Icon name="lock" size={14} /> Only you can open new files until the text is saved.</p>
    {/if}
  </div>
{/if}

<style>
  .uploads {
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li,
  .hold {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
    padding: var(--space-1-5) var(--space-2) var(--space-1-5) var(--space-3);
  }
  li + li,
  ul + :is(.note, .hold) {
    border-top: 1px solid var(--border);
  }
  .icon {
    display: grid;
    color: var(--text-muted);
  }
  .bad .icon {
    color: var(--danger);
  }
  .what {
    flex: 1 1 180px;
    min-width: 0;
  }
  .name {
    display: block;
    max-width: 100%;
    padding: 0;
    border: 0;
    background: none;
    overflow: hidden;
    color: var(--text);
    font: inherit;
    font-weight: var(--weight-medium);
    text-align: left;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  button.name {
    cursor: pointer;
  }
  button.name:hover {
    text-decoration: underline;
  }
  p {
    margin: 0;
    color: var(--text-muted);
  }
  progress {
    display: block;
    width: 100%;
    height: 4px;
    margin-top: var(--space-1);
    appearance: none;
    border: 0;
    border-radius: 2px;
    overflow: hidden;
    background: var(--surface-3);
  }
  progress::-webkit-progress-bar {
    background: var(--surface-3);
  }
  progress::-webkit-progress-value {
    background: var(--accent);
  }
  progress::-moz-progress-bar {
    background: var(--accent);
  }
  .do {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    margin-left: auto;
  }
  .percent {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .hold {
    background: var(--accent-soft);
  }
  .hold p {
    flex: 1 1 180px;
    color: var(--accent-soft-text);
  }
  .note {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1-5) var(--space-3);
  }
</style>
