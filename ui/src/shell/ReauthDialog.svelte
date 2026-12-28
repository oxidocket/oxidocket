<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // When the session ends underneath you (expired, revoked elsewhere), sign
  // in again right here: the screen, unsaved text and open panels stay as
  // they were, and live updates resume. Other accounts and SSO go through
  // the sign-on page: drafts wait in the tab for the same person.
  import Dialog from '../components/Dialog.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import { ApiError } from '../lib/api.js';
  import { endSession, login, session } from '../state/session.svelte.js';
  import { lostFiles, settleDrafts } from '../state/leaveGuard.js';
  import { live } from '../state/live.svelte.js';
  import { nav, navigate } from '../state/nav.svelte.js';

  let password = $state('');
  let error = $state('');
  let busy = $state(false);
  // Never stacked under "You're now signed in as …": a different account wins.
  const open = $derived(session.status === 'authed' && session.expired && !session.switchedTo);
  const local = $derived(!session.user?.auth_source || session.user.auth_source === 'local');
  const name = $derived(session.user?.display_name || session.user?.username || '');

  async function submit(e) {
    e.preventDefault();
    busy = true;
    error = '';
    try {
      await login(session.user.username, password);
      password = '';
      live.resume();
    } catch (err) {
      // The server answers a wrong password and a deactivated account alike
      // (no account enumeration), so the message covers both.
      error =
        err instanceof ApiError && err.status === 401
          ? "That password didn't work. If you're sure it's right, this account may not be able to sign on right now. Contact an administrator."
          : err.message;
    } finally {
      busy = false;
    }
  }

  // Another tab signed in as someone else: this tab would now act as them.
  // Say so and reload as that person (writes are blocked meanwhile).
  const switched = $derived(session.status === 'authed' ? session.switchedTo : null);
  const switchedName = $derived(switched ? switched.display_name || switched.username : '');
  $effect(() => {
    if (!switched) return;
    const t = setTimeout(() => location.reload(), 4000);
    return () => clearTimeout(t);
  });

  // Not while a sign-on is on its way: its session would arrive after this one ended.
  function elsewhere() {
    const next = nav.href;
    // The last words are still in the open editor, and nobody has drafts after this.
    settleDrafts();
    endSession();
    navigate(`/login?next=${encodeURIComponent(next)}`, { force: true });
  }
</script>

<Dialog open={open} dismissible={false} title="Sign on again to continue" description={local ? 'Your session ended. Sign on here and everything on this screen stays as it is, including unsaved text.' : 'Your session ended.'}>
  {#if local}
    <form id="reauth" class="form" onsubmit={submit}>
      <Input label="Account" value="{name} ({session.user?.username})" readonly />
      <Input label="Password" type="password" bind:value={password} {error} autocomplete="current-password" autofocus required />
    </form>
    <p class="kept">“Use another account” leaves this screen. {@render kept()}</p>
  {:else}
    <p>You signed on with your organization's sign-on. Continue there and you'll come back to this page.</p>
    <p class="kept">{@render kept()}</p>
  {/if}
  {#snippet kept()}
    Unsaved text of pages, descriptions and comments is kept in this tab until someone else signs on. Anything else that is not saved, such as a new issue or changed settings, will be gone. {open ? lostFiles() : ''}
  {/snippet}
  {#snippet footer()}
    <Button variant="ghost" disabled={busy} onclick={elsewhere}>{local ? 'Use another account' : 'Continue to sign-on'}</Button>
    {#if local}<Button variant="primary" type="submit" form="reauth" loading={busy} disabled={!password}>Sign on</Button>{/if}
  {/snippet}
</Dialog>

<Dialog open={!!switched} dismissible={false} title="You're now signed on as {switchedName}" description="Another tab in this browser signed on with a different account. This page reloads as {switchedName} so nothing is done under the wrong name.">
  {#snippet footer()}
    <Button variant="primary" onclick={() => location.reload()}>Reload now</Button>
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .kept {
    margin-top: var(--space-4);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
</style>
