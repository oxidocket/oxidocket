<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Above every signed-in page: some of your API tokens expire soon. The email
  // says the same to people who are away.
  import { untrack } from 'svelte';
  import InstanceBanner from '../components/InstanceBanner.svelte';
  import { noticeText } from '../lib/tokenExpiry.js';
  import { session } from '../state/session.svelte.js';
  import { dismissWarnings, followTokens, tokens, warnings } from '../state/tokens.svelte.js';

  const viewer = $derived(session.switchedTo ? null : session.user?.id);
  $effect(() => {
    const id = viewer;
    if (id) return untrack(() => followTokens(id));
  });

  const due = $derived(warnings());
</script>

{#if due.length}
  <InstanceBanner banner={{ severity: 'warning' }} role="status" label="API tokens" dismissLabel="Dismiss this warning" ondismiss={dismissWarnings}>
    {noticeText(due, tokens.now)} <a href="/settings/tokens">Review your tokens</a>
  </InstanceBanner>
{/if}
