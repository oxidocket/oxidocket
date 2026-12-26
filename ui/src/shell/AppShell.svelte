<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Sidebar from './Sidebar.svelte';
  import InstanceNotices from './InstanceNotices.svelte';
  import TokenNotice from './TokenNotice.svelte';
  import TopBar from './TopBar.svelte';
  import CommandPalette from './CommandPalette.svelte';
  import ShortcutsHelp from './ShortcutsHelp.svelte';
  import CreateIssueDialog from '../issues/CreateIssueDialog.svelte';
  import ReauthDialog from './ReauthDialog.svelte';
  import ConfirmHost from './ConfirmHost.svelte';
  import { ui } from '../state/ui.svelte.js';

  /** @type {{ children: import('svelte').Snippet }} */
  let { children } = $props();

  // Below 900px the sidebar becomes a drawer; hide it from the tab order when closed.
  let mobile = $state(false);
  $effect(() => {
    const mq = matchMedia('(max-width: 900px)');
    const sync = () => {
      mobile = mq.matches;
      if (!mobile) ui.mobileNavOpen = false;
    };
    sync();
    mq.addEventListener('change', sync);
    return () => mq.removeEventListener('change', sync);
  });

  // Opening the drawer moves focus into it; closing returns focus to the opener.
  /** @type {HTMLElement} */ let side = $state();
  let opener = null;
  $effect(() => {
    if (!mobile) return;
    if (ui.mobileNavOpen) {
      opener = document.activeElement;
      queueMicrotask(() => side?.querySelector('a')?.focus());
    } else if (opener?.isConnected) {
      opener.focus();
      opener = null;
    }
  });

  function onKeydown(e) {
    if (e.key === 'Escape' && mobile && ui.mobileNavOpen) {
      e.preventDefault();
      ui.mobileNavOpen = false;
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

<a class="skip" href="#main" data-native>Skip to content</a>
<div class="shell" class:collapsed={ui.sidebarCollapsed}>
  <div class="side" bind:this={side} inert={mobile && !ui.mobileNavOpen}>
    <Sidebar />
  </div>
  {#if mobile && ui.mobileNavOpen}
    <button class="scrim" type="button" aria-label="Close navigation" onclick={() => (ui.mobileNavOpen = false)}></button>
  {/if}
  <div class="main-col">
    <InstanceNotices />
    <TokenNotice />
    <TopBar />
    <main id="main" tabindex="-1">
      {@render children()}
    </main>
  </div>
</div>
<CommandPalette />
<ShortcutsHelp />
<CreateIssueDialog />
<ConfirmHost />
<ReauthDialog />

<style>
  .shell {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    min-height: 100dvh;
  }
  .main-col {
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  main {
    flex: 1;
  }
  main:focus {
    outline: none;
  }
  .skip {
    position: fixed;
    left: var(--space-3);
    top: var(--space-3);
    z-index: calc(var(--z-toast) + 1);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--accent-solid);
    color: var(--on-accent);
    font-weight: var(--weight-semibold);
    translate: 0 -200%;
  }
  .skip:focus-visible {
    translate: 0 0;
  }
  .scrim {
    position: fixed;
    inset: 0;
    z-index: calc(var(--z-topbar) + 1);
    border: 0;
    background: var(--scrim);
    animation: fade var(--dur-2) var(--ease-out);
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @media (max-width: 900px) {
    .shell {
      grid-template-columns: minmax(0, 1fr);
    }
    .side {
      position: fixed;
      z-index: calc(var(--z-topbar) + 2);
    }
  }
</style>
