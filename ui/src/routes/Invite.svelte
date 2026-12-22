<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Accepting an invitation. The emailed link is /invite#<token>: a fragment
  // reaches no server, and the page takes it out of the address bar and posts
  // it in a body. It is kept in memory only, so a reload needs the link again.
  import { untrack } from 'svelte';
  import AccountForm from '../components/AccountForm.svelte';
  import AuthCard from '../components/AuthCard.svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { instance, loadInstance, DEFAULT_NAME } from '../state/instance.svelte.js';
  import { nav, navigate } from '../state/nav.svelte.js';
  import { acceptInvitation, logout, session } from '../state/session.svelte.js';

  $effect(() => {
    loadInstance();
  });

  let token = '';
  /** @type {{ email: string, expires_at: string, password_min_length: number } | null} */
  let invitation = $state(null);
  /** Why there is no form: a text, and whether trying again may help. */
  /** @type {{ text: string, retry?: boolean } | null} */
  let problem = $state({ text: 'Open the link in your invitation email to create your account. After a reload, open it again.' });

  // Also runs when another invitation is opened in this tab.
  $effect(() => {
    const at = nav.href.indexOf('#');
    if (at < 0 || at === nav.href.length - 1) return;
    const found = nav.href.slice(at + 1);
    untrack(() => {
      token = found;
      navigate(nav.path, { replace: true, scroll: false });
      lookUp();
    });
  });

  async function lookUp() {
    const mine = token;
    invitation = problem = null;
    try {
      const found = await api.post('/auth/invitations/lookup', { token: mine }, { auth: false });
      if (mine === token) invitation = found;
    } catch (err) {
      if (mine === token) stop(err) || (problem = { text: refused(err), retry: true });
    }
  }

  /** Replace the form when no input could change the answer. */
  function stop(err) {
    const status = err instanceof ApiError ? err.status : 0;
    if (status !== 404 && status !== 403) return false;
    problem = {
      text:
        status === 404
          ? "This invitation can't be used. It may have expired, been replaced by a newer one, or been used already. If you have an account, sign on; otherwise ask for a new invitation."
          : `The server doesn't take this invitation: ${err.message}.`,
    };
    invitation = null;
    return true;
  }

  function refused(err) {
    if (stop(err)) return '';
    if (err instanceof ApiError && err.status === 429) return 'Too many attempts just now. Wait a few minutes and try again.';
    return err.message;
  }

  async function create(account) {
    await acceptInvitation({ token, ...account });
    navigate('/', { replace: true });
  }

  let leaving = $state(false);
  async function signOut() {
    leaving = true;
    // Signed out here either way (see logout).
    await logout().catch(() => {});
    leaving = false;
  }
</script>

<AuthCard title="Accept your invitation" lede={instance.name === DEFAULT_NAME ? 'Join your team on OxiDocket.' : `Join your team on ${instance.name}.`}>
  {#if problem}
    <p class="auth-note" role="status"><Icon name="info" size={16} /><span>{problem.text}</span></p>
    {#if problem.retry}
      <Button size="lg" block onclick={lookUp}>Try again</Button>
    {:else}
      <Button href="/login" size="lg" block>Go to sign on</Button>
    {/if}
  {:else if !invitation}
    <Skeleton lines={5} />
  {:else if session.status === 'authed'}
    <p class="auth-note" role="status">
      <Icon name="info" size={16} />
      <span>You are signed on as {session.user?.display_name || session.user?.username}. To create a new account for {invitation.email}, sign out first.</span>
    </p>
    <Button size="lg" block loading={leaving} onclick={signOut}>Sign out</Button>
    <Button href="/" variant="ghost" size="lg" block>Stay signed on and go back</Button>
  {:else}
    <AccountForm min={invitation.password_min_length} {refused} {create}>
      {#snippet emailField(error)}
        <Input label="Email" type="email" value={invitation?.email} {error} readonly hint="The address you were invited with. You can sign on with it too." />
      {/snippet}
    </AccountForm>
    <p class="auth-foot">Already have an account? <a href="/login">Sign on</a></p>
  {/if}
</AuthCard>
