<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The only place untrusted Markdown becomes HTML: renderMarkdown sanitises
  // it (lib/markdown.js). Never render issue text with {@html} anywhere else.
  import '../styles/markdown.css';
  import { renderMarkdown } from '../lib/markdown.js';
  import { session } from '../state/session.svelte.js';
  import { mentionNames } from '../lib/mentions.js';
  import { mentionResolver, requestMentions } from '../state/mentions.svelte.js';

  /** `project` (key): resolve @mentions of people who can see it into chips.
   * @type {{ source: string|null|undefined, empty?: string, compact?: boolean, project?: string }} */
  let { source, empty = '', compact = false, project = '' } = $props();
  const names = $derived(project ? mentionNames(source) : []);
  $effect(() => requestMentions(project, names));
  // Remote images only if you opted in (Settings, Appearance): they reveal your IP.
  const html = $derived(
    renderMarkdown(source, {
      remoteImages: session.prefs.remote_images === true,
      mentions: names.length ? mentionResolver(project) : undefined,
    }),
  );
</script>

<!-- A boundary, so one unrenderable comment never takes down the feed around it. -->
<svelte:boundary onerror={(e) => console.warn('Markdown failed to render', e)}>
  {#if html}
    <div class="markdown" class:compact>{@html html}</div>
  {:else if empty}
    <p class="markdown-empty">{empty}</p>
  {/if}
  {#snippet failed()}
    <pre class="markdown-fallback">{source}</pre>
  {/snippet}
</svelte:boundary>
