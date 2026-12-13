<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Self-registration (POST /auth/signup), linked from the sign-on page only
  // when GET /auth/signup says it is open.
  import { untrack } from 'svelte';
  import AuthCard from '../components/AuthCard.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Icon from '../components/Icon.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import NewPassword from '../components/NewPassword.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { focusFirstInvalid } from '../lib/forms.js';
  import { DEFAULT_MIN_LENGTH, newPasswordErrors } from '../lib/password.js';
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

  let username = $state('');
  let displayName = $state('');
  let email = $state('');
  let password = $state('');
  let confirm = $state('');
  /** @type {Record<string, string[]>} */ let errors = $state({});
  let formError = $state('');
  let busy = $state(false);

  // An error goes away as soon as its field is edited (it is re-checked on submit).
  /** @type {Record<string, string>} */ let lastValues = {};
  const values = () => ({ username, display_name: displayName, email, password, confirm });
  $effect(() => {
    const now = values();
    untrack(() => {
      const edited = Object.keys(now).filter((k) => now[k] !== lastValues[k]);
      if (edited.some((k) => errors[k] || (k === 'password' && errors.new_password))) {
        const next = { ...errors };
        for (const k of edited) delete next[k];
        if (edited.includes('password')) delete next.new_password;
        errors = next;
      }
      lastValues = now;
    });
  });

  function check() {
    /** @type {Record<string, string[]>} */
    const e = {};
    if (!username.trim()) e.username = ['Choose a username.'];
    if (domains.length && !email.trim()) e.email = [`Use your address at ${domainsPhrase(domains)}.`];
    else if (domains.length && !emailAllowed(email.trim(), domains)) e.email = [`Sign-up is limited to addresses at ${domainsPhrase(domains)}.`];
    return { ...e, ...newPasswordErrors(password, confirm, min) };
  }

  async function submit(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    formError = '';
    // Errors found now belong to these values, even if the clearing effect
    // has not seen the latest keystrokes yet (autofill, then Enter).
    lastValues = values();
    errors = check();
    if (Object.keys(errors).length) return focusFirstInvalid(formEl);
    busy = true;
    try {
      // On success the app takes over (signed-in users never stay here).
      await signup({ username: username.trim(), password, email: email.trim() || null, display_name: displayName.trim() || null });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        focusFirstInvalid(formEl);
      } else if (err instanceof ApiError && err.status === 403) {
        settings = settings && { ...settings, enabled: false };
      } else if (err instanceof ApiError && err.status === 429) {
        formError = 'Too many sign-ups from your network just now. Wait a few minutes and try again.';
      } else {
        formError = err.message;
      }
    } finally {
      busy = false;
    }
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
    <form class="auth-form" onsubmit={submit} novalidate>
      <Input label="Username" bind:value={username} error={errors.username} autocomplete="username" autocapitalize="none" spellcheck="false" maxlength={64} required autofocus hint="Letters, digits, dots, dashes and underscores." />
      <Input label="Display name" bind:value={displayName} error={errors.display_name} autocomplete="name" maxlength={100} optional />
      <Input
        label="Email"
        type="email"
        bind:value={email}
        error={errors.email}
        autocomplete="email"
        optional={!domains.length}
        required={domains.length > 0}
        hint={domains.length ? `Use your address at ${domainsPhrase(domains)}.` : 'You can sign on with it instead of your username.'}
      />
      <NewPassword bind:value={password} bind:confirm label="Password" {min} errors={{ new_password: errors.password ?? errors.new_password, confirm: errors.confirm }} />

      {#if formError}
        <p class="auth-error" role="alert"><Icon name="alert" size={16} />{formError}</p>
      {/if}

      <Button type="submit" variant="primary" size="lg" block loading={busy}>{busy ? 'Creating your account…' : 'Create account'}</Button>
    </form>
    <p class="auth-foot">Already have an account? <a href="/login">Sign on</a></p>
  {/if}
</AuthCard>
