<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Self-registration (POST /auth/signup), linked from the sign-on page only
  // when GET /auth/signup says it is open.
  import AccountForm from '../components/AccountForm.svelte';
  import AuthCard from '../components/AuthCard.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Icon from '../components/Icon.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { DEFAULT_MIN_LENGTH } from '../lib/password.js';
  import { domainsPhrase, emailAllowed } from '../lib/signup.js';
  import { signup } from '../state/session.svelte.js';
  import { instance, loadInstance, DEFAULT_NAME } from '../state/instance.svelte.js';

  $effect(() => {
    loadInstance();
  });

  /** @type {{ enabled: boolean, mode: string, allowed_domains: string[], password_min_length?: number } | null} */
  let settings = $state(null);
  let loadFailed = $state(false);
  $effect(() => {
    api
      .get('/auth/signup', { auth: false })
      .then((s) => (settings = s))
      .catch(() => (loadFailed = true));
  });
  const min = $derived(settings?.password_min_length ?? DEFAULT_MIN_LENGTH);
  const domains = $derived(settings?.mode === 'domains' ? (settings.allowed_domains ?? []) : []);

  let email = $state('');
  function emailErrors() {
    if (!domains.length) return [];
    if (!email.trim()) return [`Use your address at ${domainsPhrase(domains)}.`];
    return emailAllowed(email.trim(), domains) ? [] : [`Sign-up is limited to addresses at ${domainsPhrase(domains)}.`];
  }

  // On success the app takes over (signed-in users never stay here).
  const create = (account) => signup({ ...account, email: email.trim() || null });

  function refused(err) {
    if (err instanceof ApiError && err.status === 403) {
      settings = settings && { ...settings, enabled: false };
      return '';
    }
    if (err instanceof ApiError && err.status === 429) return 'Too many sign-ups from your network just now. Wait a few minutes and try again.';
    return err.message;
  }
</script>

<AuthCard title="Create your account" lede={instance.name === DEFAULT_NAME ? 'Join your team on OxiDocket.' : `Join your team on ${instance.name}.`}>
  {#if !settings && !loadFailed}
    <Skeleton lines={5} />
  {:else if loadFailed || !settings?.enabled}
    <p class="auth-note" role="status">
      <Icon name="info" size={16} />
      <span>{loadFailed ? "Sign-up isn't available right now." : 'This server doesn’t take sign-ups.'} Ask an administrator to create an account for you.</span>
    </p>
    <Button href="/login" size="lg" block>Back to sign on</Button>
  {:else}
    <AccountForm {min} {email} {emailErrors} {refused} {create}>
      {#snippet emailField(error)}
        <Input
          label="Email"
          type="email"
          bind:value={email}
          {error}
          autocomplete="email"
          optional={!domains.length}
          required={domains.length > 0}
          hint={domains.length ? `Use your address at ${domainsPhrase(domains)}.` : 'You can sign on with it instead of your username.'}
        />
      {/snippet}
    </AccountForm>
    <p class="auth-foot">Already have an account? <a href="/login">Sign on</a></p>
  {/if}
</AuthCard>
