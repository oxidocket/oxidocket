<script>
  import { untrack } from 'svelte';
  import AppShell from './shell/AppShell.svelte';
  import ForcedPasswordChange from './shell/ForcedPasswordChange.svelte';
  import RouteView from './shell/RouteView.svelte';
  import Toaster from './components/Toaster.svelte';
  import Logo from './components/Logo.svelte';
  import Button from './components/Button.svelte';
  import { nav, navigate, page, startRouter } from './state/nav.svelte.js';
  import { session, loadSession } from './state/session.svelte.js';
  import { instance } from './state/instance.svelte.js';
  import { initTheme } from './state/theme.svelte.js';
  import { loadProjects, resetProjects } from './state/projects.svelte.js';
  import { boundCommands } from './state/commands.js';
  import { createKeymap, isMacPlatform } from './lib/keymap.js';
  import { safeRedirect } from './lib/router.js';
  import { crumbsFor, documentTitle } from './shell/crumbs.js';

  const isPublic = $derived(!!nav.route?.public);

  // Once, at start. (These read reactive state; tracked, every navigation
  // re-ran them, refetching /me and treating a 401 as a fresh sign-out.)
  $effect(() =>
    untrack(() => {
      const stopTheme = initTheme();
      startRouter();
      loadSession();
      // Fetch the current screen's code while the session loads, not after.
      nav.route?.load?.().catch(() => {});
      return stopTheme;
    }),
  );

  // Auth gating: anonymous users go to sign-in (remembering where they were);
  // signed-in users never see the sign-in screen.
  $effect(() => {
    if (session.status === 'anon' && !isPublic && nav.route) {
      const next = nav.href === '/' ? '' : `?next=${encodeURIComponent(nav.href)}`;
      // Forced: an ended session must reach sign-in even past an unsaved-edits guard.
      navigate(`/login${next}`, { replace: true, force: true });
    } else if (session.status === 'authed' && (nav.route?.name === 'login' || nav.route?.name === 'signup')) {
      navigate(safeRedirect(nav.query.next), { replace: true });
    }
  });

  $effect(() => {
    // Not while a forced password change is pending: the server refuses it.
    if (session.status === 'authed' && !session.user?.must_change_password) loadProjects();
    else if (session.status === 'anon') resetProjects();
  });

  $effect(() => {
    document.title = documentTitle(crumbsFor(nav, page), instance.name);
  });

  // Global shortcuts, only for signed-in users. While a modal is open only
  // global chords (⌘K) work, so `g p` can't navigate behind a dialog.
  // Rebuilt when screens register or remove context commands.
  const keymap = $derived(createKeymap(boundCommands(), { isMac: isMacPlatform() }));
  function onKeydown(e) {
    if (session.status !== 'authed' || isPublic || e.defaultPrevented) return;
    keymap.handle(e, { onlyGlobal: !!document.querySelector('dialog[open]') });
  }
</script>

<svelte:window onkeydown={onKeydown} />

{#if session.status === 'loading'}
  <div class="splash" aria-busy="true" aria-label="Loading OxiDocket">
    <Logo size={40} wordmark={false} />
  </div>
{:else if session.status === 'unreachable'}
  <div class="splash">
    <div class="down">
      <Logo size={32} />
      <h1>Can't reach the OxiDocket server</h1>
      <p>The server didn't respond. Check your connection, or ask your administrator whether OxiDocket is running.</p>
      <Button variant="primary" icon="refresh" onclick={() => ((session.status = 'loading'), loadSession())}>Try again</Button>
    </div>
  </div>
{:else if session.status === 'authed' && session.user?.must_change_password}
  <!-- An administrator-issued password must be replaced before anything else. -->
  <ForcedPasswordChange />
{:else if isPublic}
  <RouteView />
{:else if session.status === 'authed'}
  <AppShell>
    <RouteView />
  </AppShell>
{/if}

<Toaster />

<style>
  .splash {
    display: grid;
    place-items: center;
    min-height: 100dvh;
    padding: var(--space-6);
  }
  .splash[aria-busy='true'] :global(.logo) {
    animation: breathe 1.6s var(--ease-in-out) infinite;
  }
  @keyframes breathe {
    50% {
      opacity: 0.45;
    }
  }
  .down {
    display: grid;
    justify-items: start;
    gap: var(--space-4);
    max-width: 440px;
  }
  .down h1 {
    margin-top: var(--space-4);
  }
  .down p {
    color: var(--text-muted);
  }
</style>
