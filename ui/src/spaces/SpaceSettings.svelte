<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What only the owner of a space sees: its name, who can read it, whom it is
  // shared with, what administrators can do, and the export. That is all there is
  // while personal spaces are switched off.
  import Button from '../components/Button.svelte';
  import Choices from '../components/Choices.svelte';
  import DocsLink from '../components/DocsLink.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import Members from '../issues/settings/Members.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { focusFirstInvalid } from '../lib/forms.js';
  import { pagesHref } from '../lib/pages/paths.js';
  import { confirmAction } from '../state/confirm.svelte.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { failToast } from '../state/issues.svelte.js';
  import { correctAddress } from '../state/nav.svelte.js';
  import { adoptSpace } from '../state/spaces.svelte.js';
  import { saved } from '../state/toasts.svelte.js';
  import ExportSpace from './ExportSpace.svelte';
  import NameField from './NameField.svelte';
  import { HONEST, SPACE_VISIBILITY } from './words.js';

  /** @type {{ meta: any }} */
  let { meta } = $props();
  const space = $derived(meta.space);
  const off = $derived(space.read_only === 'switched_off');

  // svelte-ignore state_referenced_locally (the field starts with the name it has)
  let name = $state(space.name);
  let errors = $state(/** @type {string[]} */ ([]));
  let busy = $state(false);
  let visibility = $derived(space.visibility);

  $effect(() => {
    // From "Shared with 3 people" above the pages.
    if (location.hash === '#people') setTimeout(() => document.getElementById('people')?.scrollIntoView({ block: 'start' }), 60);
  });

  async function rename(e) {
    e.preventDefault();
    const form = e.currentTarget;
    busy = true;
    errors = [];
    try {
      const next = await api.patch('/me/space', { name: name.trim() });
      name = next.name;
      adoptSpace(next);
      correctAddress(pagesHref({ space: next.name }, { view: 'settings' }));
      saved(next.name, { verb: 'is the new name of your space' });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) errors = err.fieldErrors.name ?? [err.message];
      else if (err?.problem?.type === 'too_many_names') errors = ['You gave up five names in the last 90 days, and more are not possible. Take one of them back, or wait until one is free again.'];
      else return failToast('Your space wasn’t renamed', err);
      focusFirstInvalid(form);
    } finally {
      busy = false;
    }
  }

  async function show(to) {
    const before = space.visibility;
    visibility = to;
    if (to === 'internal') {
      const yes = await confirmAction({
        title: 'Let everyone read your space?',
        body: 'Everyone who is signed on can read all pages in it, now and later. People you choose can still write.',
        confirmLabel: 'Let everyone read it',
        cancelLabel: 'Keep it as it is',
      });
      if (!yes) return void (visibility = before);
    }
    const set = async (v) => adoptSpace(await api.patch('/me/space', { visibility: v }));
    try {
      await set(to);
      saved('Your space', { verb: to === 'internal' ? 'can be read by everyone' : 'can only be read by people you choose', undo: () => set(before) });
    } catch (err) {
      visibility = before;
      failToast('Who can read it wasn’t changed', err);
    }
  }
</script>

<header class="head">
  <div class="grow">
    <h1 tabindex="-1">{off ? 'Your personal space' : 'Sharing and settings'}</h1>
    <p>{off ? meta.readOnly : 'Of your personal space.'}</p>
  </div>
  <Button href={pagesHref({ space: space.name })}>Back to pages</Button>
</header>

{#if !off}
<fieldset class="content" disabled={writesPaused()}>
  <PausedNote />
  <section class="panel card" aria-labelledby="vis-h">
    <h2 id="vis-h">Who can read it</h2>
    <p class="lede">This is for the whole space, with every page in it.</p>
    <Choices name="space-visibility" items={SPACE_VISIBILITY} value={visibility} onchange={show} labelledby="vis-h" />
  </section>

  <div id="people"><Members {meta} /></div>

  <section class="panel card" aria-labelledby="name-h">
    <h2 id="name-h">Name</h2>
    <p class="lede">It is part of every address in your space. The old name stays yours for 90 days: nobody else can take it, and you can go back to it. You can have five such names at most.</p>
    <form class="rename" onsubmit={rename} novalidate>
      <NameField bind:value={name} current={space.name} {errors} />
      <Button type="submit" loading={busy} disabled={!name.trim() || name.trim() === space.name}>Rename</Button>
    </form>
  </section>

  <section class="panel card" aria-labelledby="adm-h">
    <h2 id="adm-h">What administrators can do</h2>
    {#each HONEST as line (line)}<p class="lede">{line}</p>{/each}
    <DocsLink path="personal-spaces.md">Read more about personal spaces</DocsLink>
  </section>
</fieldset>
{/if}
<div class="content" class:after={!off}><ExportSpace /></div>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    max-width: 820px;
    margin-bottom: var(--space-6);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  h1:focus {
    outline: none;
  }
  .head p {
    margin: 0;
    color: var(--text-muted);
  }
  .content {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-5);
    min-width: 0;
    max-width: 820px;
    margin: 0;
    padding: 0;
    border: 0;
  }
  .after {
    margin-top: var(--space-5);
  }
  .content :global(.card) {
    padding: var(--space-6);
  }
  .content :global(.card > h2) {
    font-size: var(--text-lg);
  }
  .content :global(.card > .lede) {
    margin: var(--space-1) 0 var(--space-5);
    max-width: 62ch;
    color: var(--text-muted);
  }
  section[aria-labelledby='adm-h'] .lede {
    margin-bottom: var(--space-3);
  }
  #people {
    min-width: 0;
    scroll-margin-top: calc(var(--topbar-height) + var(--space-4));
  }
  .rename {
    display: grid;
    grid-template-columns: minmax(0, 420px) auto;
    align-items: start;
    gap: var(--space-3);
  }
  /* In line with the field, below its label. */
  .rename > :global(.btn) {
    margin-top: calc(var(--text-sm) * 1.5 + var(--space-1-5));
    justify-self: start;
  }
  .rename > :global(.visually-hidden) {
    grid-row: 2;
  }
  @media (max-width: 560px) {
    .head {
      flex-wrap: wrap;
    }
    .content :global(.card) {
      padding: var(--space-4);
    }
    .rename {
      grid-template-columns: minmax(0, 1fr);
    }
    .rename > :global(.btn) {
      margin-top: 0;
    }
  }
</style>
