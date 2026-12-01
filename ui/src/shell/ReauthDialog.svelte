<script>
  // When the session ends underneath you (expired, revoked elsewhere), sign
  // in again right here: the screen, unsaved text and open panels stay as
  // they were, and live updates resume. Other accounts and SSO go through
  // the sign-in page.
  import Dialog from '../components/Dialog.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import { ApiError } from '../lib/api.js';
  import { endSession, login, session } from '../state/session.svelte.js';
  import { live } from '../state/live.svelte.js';
  import { nav, navigate } from '../state/nav.svelte.js';

  let password = $state('');
  let error = $state('');
  let busy = $state(false);
  const open = $derived(session.status === 'authed' && session.expired);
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
      error = err instanceof ApiError && err.status === 401 ? 'That password is not right.' : err.message;
    } finally {
      busy = false;
    }
  }

  function elsewhere() {
    const next = nav.href;
    endSession();
    navigate(`/login?next=${encodeURIComponent(next)}`);
  }
</script>

<Dialog open={open} dismissible={false} title="Sign in again to continue" description="Your session ended. Everything on this screen, including unsaved text, is kept.">
  {#if local}
    <form id="reauth" class="form" onsubmit={submit}>
      <Input label="Account" value="{name} ({session.user?.username})" readonly />
      <Input label="Password" type="password" bind:value={password} {error} autocomplete="current-password" autofocus required />
    </form>
  {:else}
    <p>You signed in with your organisation's sign-in. Continue there and you'll come back to this page.</p>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={elsewhere}>{local ? 'Use another account' : 'Continue to sign-in'}</Button>
    {#if local}<Button variant="primary" type="submit" form="reauth" loading={busy} disabled={!password}>Sign in</Button>{/if}
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
</style>
