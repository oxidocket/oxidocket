<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The space that the files of a project take, and those that no text uses.
  import { api } from '../../lib/api.js';
  import { sizeText } from '../../lib/attachments.js';
  import { errorText } from '../../state/issues.svelte.js';
  import UnusedFiles from '../../uploads/UnusedFiles.svelte';

  /** @type {{ meta: any }} */
  let { meta } = $props();
  let usage = $state.raw(null);
  let problem = $state('');
  async function load() {
    try {
      usage = await api.get(`/projects/${encodeURIComponent(meta.key)}/attachments/usage`);
      problem = '';
    } catch (e) {
      problem = errorText(e);
    }
  }
  $effect(() => {
    void meta.key;
    load();
  });
  const share = $derived(usage ? usage.bytes / usage.max_bytes : 0);
</script>

<section class="panel card" aria-labelledby="space-h">
  <h2 id="space-h">Space for files</h2>
  {#if usage}
    <p class="lede">
      {usage.files === 1 ? '1 file takes' : `${usage.files} files take`} {sizeText(usage.bytes)} of {sizeText(usage.max_bytes)}. One file can be up to {sizeText(usage.max_file_bytes)}.
    </p>
    <div class="meter" class:full={share > 0.9} role="meter" aria-label="Space used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(share * 100)}><span style="width: {Math.min(100, share * 100)}%"></span></div>
  {:else if problem}
    <p class="lede" role="alert">{problem}</p>
  {/if}
</section>
<section class="panel card" aria-labelledby="unused-h">
  <h2 id="unused-h">Unused files</h2>
  <p class="lede">No text uses these. They are deleted 30 days after their last use. Only the people who uploaded them can open them, so you see no names of theirs.</p>
  <UnusedFiles project={meta.key} empty="There are no unused files." ondeleted={load} />
</section>

<style>
  .meter {
    height: 8px;
    border-radius: 4px;
    overflow: hidden;
    background: var(--surface-3);
  }
  .meter span {
    display: block;
    height: 100%;
    min-width: 2px;
    background: var(--accent);
  }
  .meter.full span {
    background: var(--danger);
  }
</style>
