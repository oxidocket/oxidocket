<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Shown instead of the app while an administrator-issued password must be
  // replaced (`must_change_password`). The server refuses everything else for
  // this account until it is done, so this is the only way forward.
  import AuthCard from '../components/AuthCard.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Icon from '../components/Icon.svelte';
  import NewPassword from '../components/NewPassword.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { focusFirstInvalid } from '../lib/forms.js';
  import { DEFAULT_MIN_LENGTH, newPasswordErrors, passwordPolicy } from '../lib/password.js';
  import { passwordChanged, session } from '../state/session.svelte.js';
  import { signOut } from '../state/signOut.js';
  import { saved } from '../state/toasts.svelte.js';

  let min = $state(DEFAULT_MIN_LENGTH);
  $effect(() => {
    passwordPolicy().then((p) => (min = p.minLength));
  });

  // The sign-in a moment ago proved the temporary password, so it isn't
  // asked again. The server only accepts that from a fresh password
  // session; if this one is older it says so and the field appears.
  let needCurrent = $state(false);
  let current = $state('');
  let next = $state('');
  let confirm = $state('');
  /** @type {Record<string, string[]>} */ let errors = $state({});
  let formError = $state('');
  let busy = $state(false);

  async function submit(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    formError = '';
    errors = newPasswordErrors(next, confirm, min);
    if (needCurrent && !current) errors.current_password = ['Enter the password you signed on with.'];
    if (Object.keys(errors).length) return focusFirstInvalid(formEl);
    busy = true;
    try {
      // auth: false: a wrong current password must not look like an ended session.
      await api.post('/me/password', { ...(needCurrent ? { current_password: current } : {}), new_password: next }, { auth: false });
      passwordChanged();
      saved('Password', { verb: 'changed', detail: 'Welcome aboard!' });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        if (errors.current_password && !needCurrent) {
          needCurrent = true;
          errors = { ...errors, current_password: ['You signed on a while ago. Enter the temporary password again to confirm it’s you.'] };
        }
        focusFirstInvalid(formEl);
      } else if (err instanceof ApiError && err.status === 429) {
        formError = 'Too many wrong passwords. Wait a few minutes, or ask your administrator for a new one.';
      } else {
        formError = err.message;
      }
    } finally {
      busy = false;
    }
  }
</script>

<AuthCard title="Choose your password" lede="Your administrator set a temporary password for you. Pick your own to continue.">
  <form class="auth-form" onsubmit={submit} novalidate>
    <input type="text" name="username" autocomplete="username" value={session.user?.username ?? ''} hidden readonly />
    {#if needCurrent}
      <Input label="Temporary password" type="password" bind:value={current} error={errors.current_password} autocomplete="current-password" />
    {/if}
    <NewPassword bind:value={next} bind:confirm {min} {errors} autofocus />
    {#if formError}
      <p class="auth-error" role="alert"><Icon name="alert" size={16} />{formError}</p>
    {/if}
    <Button type="submit" variant="primary" size="lg" block loading={busy}>Save and continue</Button>
  </form>
  <p class="auth-foot">Signed on as <strong>{session.user?.username}</strong> · <button type="button" class="link" onclick={() => signOut()}>Sign out</button></p>
</AuthCard>

<style>
  .link {
    border: 0;
    padding: 0;
    background: none;
    color: var(--link, var(--accent));
    font: inherit;
    cursor: pointer;
    text-decoration: underline;
  }
</style>
