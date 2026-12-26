<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What someone wrote on an issue and can't save there any more, or not now.
  import { tick } from 'svelte';
  import KeptDraft from '../../components/KeptDraft.svelte';
  import { clearBasedDraft, draftFields, keptText } from '../../lib/drafts.js';

  /** `only`: which fields; all of them without it.
   * @type {{ issueKey: string, why: string, only?: (field: string) => boolean }} */
  let { issueKey, why, only = () => true } = $props();

  let fields = $state.raw([]);
  // The editors that this replaces hand over their last words as they go.
  $effect(() => {
    const [key, wanted] = [issueKey, only];
    let here = true;
    tick().then(() => here && (fields = draftFields(key).filter(wanted)));
    return () => (here = false);
  });
  const what = (field) => ({ description: 'Your description', 'description-ahead': 'Your words for the description', comment: 'Your comment' })[field] ?? 'Your change to a comment';
</script>

{#each fields as field (issueKey + field)}
  <KeptDraft draft={issueKey} load={(key) => keptText(key, field)} clear={(key) => clearBasedDraft(key, field)} what={what(field)} {why} />
{/each}
