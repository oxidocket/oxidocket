<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Below the text of an editor: the files that are not there yet, or that
  // need a decision. It is there in both modes, and the way to them by keyboard.
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import { sizeText } from '../lib/attachments.js';
  import { visibleName } from '../lib/fileNames.js';
  import { inWords } from '../lib/text.js';

  /** @type {{ uploads: import('./uploads.svelte.js').Upload[], strangers: Array<{ id: string, name: string, elsewhere: boolean }>, onshow?: (id: string) => void, onremove: (id: string) => void, onbring: (stranger: any) => void }} */
  let { uploads, strangers, onshow, onremove, onbring } = $props();

  const missing = $derived(uploads.filter((u) => u.state !== 'done'));
  const busy = $derived(missing.filter((u) => u.isUnderWay));
  // What is below must not move under someone's pointer: a file that has
  // arrived leaves the list with the last one, and not in the middle of a click.
  let pressed = $state(false);
  const release = () => setTimeout(() => (pressed = false));
  /** @type {typeof uploads} */ let listed = [];
  const rows = $derived.by(() => (listed = uploads.filter((u) => u.state !== 'done' || u.isLarge || saysPlace(u) || ((busy.length || pressed) && listed.includes(u)))));
  const isNew = $derived(uploads.some((u) => u.state === 'done'));
  const removed = $derived(uploads.filter((u) => u.state === 'done' && u.place === 'removed'));
  const unsigned = $derived(removed.filter((u) => u.unsigned));
  const asking = $derived(missing.filter((u) => u.state === 'asking'));
  const files = (n) => (n === 1 ? '1 file' : `${n} files`);
  const spoken = $derived(
    [
      busy.length ? `Uploading ${files(busy.length)}.` : asking.length ? `${files(asking.length)} not uploaded yet: there is a question about where ${asking.length === 1 ? 'it was' : 'they were'} taken.` : missing.length ? `${files(missing.length)} not uploaded.` : isNew ? 'All files are uploaded.' : '',
      !busy.length && removed.length ? `The place details found in ${inWords(removed.map((u) => u.name))} were removed.` : '',
      !busy.length && unsigned.length ? `The Content Credentials of ${inWords(unsigned.map((u) => u.name))} were removed, too.` : '',
    ].join(' ').trim(),
  );

  /** Trying the same file again would not help. */
  const HOPELESS = ['empty', 'payload_too_large', 'not_an_image'];

  /** What to say about the place where a photo or video was taken. */
  const PLACES = {
    // Not more than that: cameras also write what nobody else can read.
    removed: 'The place details found in it were removed.',
    kept: 'It may say where it was taken, and everyone who can open it can read that.',
    unchecked: 'Videos are not checked: it may say where it was taken.',
  };
  /** They are signed for the photo as it was. */
  const UNSIGNED = 'The place details found in it were removed, and its Content Credentials with them: they can name the place, and cannot be changed.';
  const saysPlace = (u) => u.place in PLACES;
  const said = (u) => [u.isLarge ? `${sizeText(u.file.size)}, kept as it is.` : '', u.place === 'removed' && u.unsigned ? UNSIGNED : (PLACES[u.place] ?? '')].filter(Boolean).join(' ') || 'Uploaded.';

  // A button that was pressed gives way to others. Whoever uses the keyboard
  // stays in the row, and not on “Cancel”, which a second press would hit.
  /** @type {HTMLElement | undefined} */ let group = $state();
  /** The row that has the focus. @type {HTMLElement | null} */ let row = null;
  const follow = ({ target }) => (row = group?.contains(target) ? target.closest('li') : null);
  $effect(() => {
    rows.forEach((u) => [u.state, u.place, u.isLarge]);
    if (row && document.activeElement === document.body) (row.isConnected ? row : group)?.focus({ preventScroll: true });
  });
</script>

{#snippet title(id, name)}
  {#if onshow}<button type="button" class="name" title="Show in the text" onclick={() => onshow(id)}>{name}</button>{:else}<span class="name">{name}</span>{/if}
{/snippet}

{#snippet smaller(u)}
  <Button size="sm" aria-label="Use a smaller copy of {u.name}" onclick={() => u.useSmaller()}>Use a smaller copy</Button>
{/snippet}

<svelte:window onfocusin={follow} onpointerdown={() => ((pressed = true), (row = null))} onpointerup={release} onpointercancel={release} />

<div class="visually-hidden" role="status">{spoken}</div>
{#if uploads.length || strangers.length}
  <div class="uploads" role="group" aria-label="Files in this text" tabindex="-1" bind:this={group}>
    {#if rows.length || strangers.length}
      <ul role="list">
        {#each rows as u (u)}
          <li class:bad={u.state === 'failed'} tabindex="-1">
            <span class="icon"><Icon name={u.state === 'failed' ? 'alert' : u.isImage ? 'image' : 'paperclip'} size={16} /></span>
            <div class="what">
              {@render title(u.id, u.name)}
              {#if u.isUnderWay}
                <progress value={u.progress} max="1" aria-label="Upload of {u.name}"></progress>
                {#if u.isChecking}<p>Checking for a place…</p>{:else if u.place === 'unchecked'}<p>{PLACES.unchecked}</p>{/if}
              {:else if u.state === 'failed'}
                <p>{u.problem.text}{#if u.problem.code === 'unused_quota_exceeded'}{' '}<a href="/settings/files" target="_blank">See your unused files</a>{/if}</p>
              {:else if u.state === 'canceled'}
                <p>Not uploaded.</p>
              {:else if u.state === 'asking'}
                <p>It may say where it was taken: that could not be checked or removed.{#if u.canShrink}{' '}A smaller copy does not say it.{/if}</p>
              {:else}
                <p>{said(u)}</p>
              {/if}
            </div>
            <div class="do">
              {#if u.isUnderWay}
                <span class="percent">{u.state === 'running' ? `${Math.floor(u.progress * 100)}%` : 'Waiting'}</span>
                <Button size="sm" variant="ghost" aria-label="Cancel the upload of {u.name}" onclick={() => u.stop()}>Cancel</Button>
              {:else if u.state === 'done'}
                {#if u.isLarge}
                  {@render smaller(u)}
                  <Button size="sm" variant="ghost" aria-label="Keep {u.name} as it is" onclick={() => u.keepLarge()}>Keep</Button>
                {/if}
                {#if u.place === 'removed'}
                  <Button size="sm" variant="ghost" aria-label="Keep the place in {u.name}" onclick={() => u.keepPlace()}>Keep the place</Button>
                {:else if u.place === 'kept' && u.canRemovePlace}
                  <Button size="sm" aria-label="Remove the place from {u.name}" onclick={() => u.keepPlace(false)}>Remove the place</Button>
                {/if}
              {:else}
                {#if u.state === 'asking'}
                  {#if u.canShrink}{@render smaller(u)}{/if}
                  <Button size="sm" aria-label="Upload as it is: {u.name}" onclick={() => u.keepPlace()}>Upload as it is</Button>
                {:else if u.canShrink && u.problem?.code === 'payload_too_large'}
                  {@render smaller(u)}
                {:else if !HOPELESS.includes(u.problem?.code)}
                  <Button size="sm" aria-label="Try again to upload {u.name}" onclick={() => u.start()}>Try again</Button>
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
              {@render title(s.id, visibleName(s.name) || 'A file')}
              <p>
                {s.elsewhere
                  ? 'This file belongs to another project, so it does not work here.'
                  : 'This file was deleted, or it belongs to a place you cannot see. If you have it, add it again.'}
              </p>
            </div>
            <div class="do">
              {#if s.elsewhere}<Button size="sm" onclick={() => onbring(s)}>Upload it here</Button>{/if}
              <Button size="sm" variant="ghost" aria-label="Remove {visibleName(s.name) || 'the file'} from the text" onclick={() => onremove(s.id)}>Remove</Button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if rows.some((u) => u.place === 'removed' || u.state === 'asking')}
      <details>
        <summary>What is checked in photos</summary>
        <p>
          GPS data, fields for a city, an address or a country, Content Credentials, and the place in notes of camera makers that are known to write one, such as
          Panasonic, FLIR and GoPro.
        </p>
        <p>Not checked: other notes that cameras keep for themselves, a place that someone typed into a title or description, and what the picture shows.</p>
      </details>
    {/if}
    {#if uploads.length}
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
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
    padding: var(--space-1-5) var(--space-2) var(--space-1-5) var(--space-3);
  }
  li:focus-visible,
  .uploads:focus-visible {
    outline-offset: -2px;
  }
  li + li,
  ul + .note,
  details,
  details + .note {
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
  details {
    padding: var(--space-1-5) var(--space-3);
    color: var(--text-muted);
  }
  summary {
    width: fit-content;
    cursor: pointer;
  }
  details p {
    max-width: 70ch;
    margin-top: var(--space-1);
  }
  .note {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1-5) var(--space-3);
  }
</style>
