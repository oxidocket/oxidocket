<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The kept draft of a page: `draft` is its key, `why` it can't be saved, or
  // `href` where to go on.
  import KeptDraft from '../components/KeptDraft.svelte';
  import { clearPageDraft, loadPageDraft } from '../lib/pages/drafts.js';

  /** @type {{ draft: string, why?: string, href?: string }} */
  let { draft, why = '', href = '' } = $props();
</script>

<KeptDraft {draft} load={loadPageDraft} clear={clearPageDraft} {why} {href} of="this page" />
