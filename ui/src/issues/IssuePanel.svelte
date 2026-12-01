<script>
  // An issue in a side panel over a list (`?issue=KEY-1`), so you keep your
  // place: the project list and search use it. Focus moves into the panel
  // when it opens (also from a deep link), and to the title once the issue
  // has loaded. The page sets `--panel-w` and makes room for it.
  import { tick } from 'svelte';
  import IssueDetail from './detail/IssueDetail.svelte';

  /** @type {{ issueKey: string, onclose: () => void }} */
  let { issueKey, onclose } = $props();

  /** @type {HTMLElement} */ let panel = $state();
  let focusTitle = true;

  $effect(() => {
    tick().then(() => (panel?.querySelector('#panel-title') ?? panel)?.focus({ preventScroll: true }));
  });
  function onReady() {
    if (!focusTitle) return;
    focusTitle = false;
    tick().then(() => panel?.querySelector('#panel-title')?.focus({ preventScroll: true }));
  }
</script>

<aside class="side-panel" bind:this={panel} tabindex="-1" aria-label="Issue {issueKey}">
  <IssueDetail {issueKey} mode="panel" headingId="panel-title" {onclose} onready={onReady} />
</aside>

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
</style>
