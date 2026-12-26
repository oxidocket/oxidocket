<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The issue side panel (`?issue=KEY-1`), shared by the project's issue
  // list and its boards: you keep your place while reading or editing an
  // issue. Focus moves into the panel when it opens (also from a deep link):
  // to the panel at once, then to the issue's title once it has loaded.
  // Pages that show it reserve `var(--panel-w)` on wide screens (while `open`).
  import { tick } from 'svelte';
  import IssueDetail from './detail/IssueDetail.svelte';

  /** `available`: the screen beside it can show issues. When that ends, an
   * issue that was already there stays, to say so and to show unsaved text.
   * @type {{ issueKey: string|null, onclose: () => void, available?: boolean, open?: boolean }} */
  let { issueKey, onclose, available = true, open = $bindable(false) } = $props();

  let seen = $state(false);
  $effect.pre(() => {
    if (!issueKey) seen = false;
  });
  const shown = $derived(!!issueKey && (available || seen));
  $effect.pre(() => {
    open = shown;
  });

  /** @type {HTMLElement} */ let panel = $state();
  const title = () => panel?.querySelector('#panel-title');

  let wasOpen = false;
  let focusTitle = false;
  $effect(() => {
    const isOpen = shown;
    if (isOpen && !wasOpen) {
      focusTitle = true;
      tick().then(() => (title() ?? panel)?.focus({ preventScroll: true }));
    }
    wasOpen = isOpen;
  });
  function onReady() {
    seen = true;
    if (!focusTitle) return;
    focusTitle = false;
    tick().then(() => title()?.focus({ preventScroll: true }));
  }
</script>

{#if shown}
  <aside class="side-panel" bind:this={panel} tabindex="-1" aria-label="Issue {issueKey}">
    <IssueDetail {issueKey} mode="panel" headingId="panel-title" {onclose} onready={onReady} />
  </aside>
{/if}

<style>
  .side-panel {
    position: fixed;
    top: var(--topbar-height);
    right: 0;
    bottom: 0;
    z-index: calc(var(--z-topbar) - 1);
    width: var(--panel-w);
    overflow-y: auto;
    overscroll-behavior: contain;
    padding: var(--space-5) var(--space-6) var(--space-12);
    background: var(--bg);
    border-left: 1px solid var(--border-strong);
    box-shadow: var(--shadow-3);
    animation: slide var(--dur-3) var(--ease-out);
  }
  .side-panel:focus {
    outline: none;
  }
  @keyframes slide {
    from {
      translate: 24px 0;
      opacity: 0;
    }
  }
  @media (max-width: 900px) {
    .side-panel {
      width: 100%;
      padding: var(--space-4);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .side-panel {
      animation: none;
    }
  }
</style>
