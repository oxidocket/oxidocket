<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Above a page that is in the trash: say so, and offer the way back.
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import { api } from '../lib/api.js';
  import { relativeTime } from '../lib/format.js';
  import { failToast } from '../state/issues.svelte.js';
  import { saved } from '../state/toasts.svelte.js';

  /** @type {{ home: import('./home.svelte.js').Home, open: import('../state/openPage.svelte.js').OpenPage, by?: string }} */
  let { home, open, by = '' } = $props();
  let busy = $state(false);

  async function restore() {
    const { id, title } = open.page;
    busy = true;
    try {
      await api.post(`/pages/${id}/restore`);
      await Promise.all([open.refresh(), home.store.load({ force: true })]);
      saved(title, { verb: 'restored' });
    } catch (e) {
      failToast(`${title} wasn't restored`, e, restore);
    } finally {
      busy = false;
    }
  }
</script>

<div class="note" role="status">
  <Icon name="trash" size={16} />
  <span>{by ? `${by} moved this page to trash` : 'This page is in the trash'} {relativeTime(open.page.deleted_at)}. After 30 days it is deleted for good.</span>
  {#if home.canEdit}<Button size="sm" loading={busy} onclick={restore}>Restore</Button>{/if}
</div>

<style>
  .note {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    margin-bottom: var(--space-6);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
  }
  .note :global(.icon) {
    color: var(--warn);
  }
  span {
    flex: 1;
    min-width: 200px;
  }
</style>
