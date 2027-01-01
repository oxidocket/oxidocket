<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The only place untrusted Markdown becomes HTML: trustedMarkdown sanitizes
  // it (lib/markdown.js). Never render issue text with {@html} anywhere else.
  import { onDestroy, untrack } from 'svelte';
  import '../styles/markdown.css';
  import { trustedMarkdown } from '../lib/markdown.js';
  import { keepSame } from '../lib/trustedTypes.js';
  import { session } from '../state/session.svelte.js';
  import { mentionNames } from '../lib/mentions.js';
  import { showReferences } from '../links/showReferences.svelte.js';
  import { mentionResolver, requestMentions } from '../state/mentions.svelte.js';
  import { publicAddress } from '../public/files.js';

  /** `project` (key): resolve @mentions of people who can see it into chips.
   * `references`: show what page links and issue keys lead to.
   * `still`: its files are only cards, and its tables are only shown, without a way to sort or filter them.
   * `visitor`: the files of a public text, for someone who only sees what is public. It has no chips then, and nothing about anyone is looked up.
   * @type {{ source: string|null|undefined, empty?: string, compact?: boolean, project?: string, references?: boolean, still?: boolean, visitor?: any[]|null }} */
  let { source, empty = '', compact = false, project = '', references = true, still = false, visitor = null } = $props();
  const names = $derived(project ? mentionNames(source) : []);
  $effect(() => requestMentions(project, names));
  // Remote images only if you opted in (Settings, Appearance): they reveal your IP.
  const same = keepSame();
  const trusted = $derived(
    same(
      trustedMarkdown(source, {
        remoteImages: session.prefs.remote_images === true,
        mentions: names.length ? mentionResolver(project) : undefined,
        address: visitor ? publicAddress(visitor) : undefined,
      }),
    ),
  );
  const html = $derived(String(trusted));

  // What shows files is loaded for a text that has one. Without it they are links.
  /** @type {HTMLElement} */ let box = $state();
  /** @type {Promise<{ update: (box: HTMLElement|null) => void, destroy: () => void }>|null} */ let files = null;
  $effect(() => {
    const here = box ?? null;
    if (still || !(html.includes('class="md-file ') || files)) return;
    files ??= import('../files/fileViews.svelte.js').then((m) => m.fileViews(visitor));
    files.then((views) => views.update(here), (e) => console.warn('Files are shown as links only', e));
  });
  onDestroy(() => files?.then((views) => views.destroy(), () => {}));
  // What sorts and filters tables is loaded for a text that has one. Without it they are tables.
  let TableReader = $state.raw(null);
  let reader = $state();
  const hasTables = $derived(!still && html.includes('<table'));
  $effect(() => {
    if (hasTables && !TableReader) import('../tables/TableReader.svelte').then((m) => (TableReader = m.default), () => {});
  });
  $effect.pre(() => {
    void html;
    untrack(() => reader?.hold());
  });
</script>

<!-- A boundary, so one unrenderable comment never takes down the feed around it. -->
<svelte:boundary onerror={(e) => console.warn('Markdown failed to render', e)}>
  {#if html}
    <div class="markdown" class:compact bind:this={box} {@attach references && !visitor && showReferences(() => html)}>{@html trusted}</div>
  {:else if empty}
    <p class="markdown-empty">{empty}</p>
  {/if}
  {#snippet failed()}
    <pre class="markdown-fallback">{source}</pre>
  {/snippet}
</svelte:boundary>
{#if hasTables && TableReader && box}
  <!-- One of its own: if sorting fails, the text is still there. -->
  <svelte:boundary onerror={(e) => console.warn('Tables cannot be sorted', e)}>
    <TableReader bind:this={reader} {box} {html} source={source ?? ''} />
    {#snippet failed()}{/snippet}
  </svelte:boundary>
{/if}
