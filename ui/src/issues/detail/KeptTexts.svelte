<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What someone wrote on an issue and can't save there any more, or not now.
  import { tick } from 'svelte';
  import KeptDraft from '../../components/KeptDraft.svelte';
  import { clearBasedDraft, draftFields, loadDraft } from '../../lib/drafts.js';

  /** `only`: which fields; all of them without it.
   * @type {{ issueKey: string, why: string, only?: (field: string) => boolean }} */
  let { issueKey, why, only = () => true } = $props();

  let fields = $state.raw([]);
  // The editors that this replaces hand over their last words as they go.
  $effect(() => {
    const key = issueKey;
    let here = true;
    tick().then(() => here && (fields = draftFields(key).filter(only)));
    return () => (here = false);
  });
  const what = (field) => ({ description: 'Your description', comment: 'Your comment' })[field] ?? 'Your change to a comment';
</script>

{#each fields as field (issueKey + field)}
  <KeptDraft draft={issueKey} load={(key) => ({ title: '', body: loadDraft(key, field) ?? '' })} clear={(key) => clearBasedDraft(key, field)} what={what(field)} {why} />
{/each}
