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
  import { logout, passwordChanged, session } from '../state/session.svelte.js';
  import { saved } from '../state/toasts.svelte.js';

  let min = $state(DEFAULT_MIN_LENGTH);
  $effect(() => {
    passwordPolicy().then((p) => (min = p.minLength));
  });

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
    if (!current) errors.current_password = ['Enter the password you signed in with.'];
    if (Object.keys(errors).length) return focusFirstInvalid(formEl);
    busy = true;
    try {
      // auth: false: a wrong current password must not look like an ended session.
      await api.post('/me/password', { current_password: current, new_password: next }, { auth: false });
      passwordChanged();
      saved('Password', { verb: 'changed', detail: 'Welcome aboard!' });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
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
    <Input label="Temporary password" type="password" bind:value={current} error={errors.current_password} autocomplete="current-password" autofocus hint="The one you just signed in with." />
    <NewPassword bind:value={next} bind:confirm {min} {errors} />
    {#if formError}
      <p class="auth-error" role="alert"><Icon name="alert" size={16} />{formError}</p>
    {/if}
    <Button type="submit" variant="primary" size="lg" block loading={busy}>Save and continue</Button>
  </form>
  <p class="auth-foot">Signed in as <strong>{session.user?.username}</strong> · <button type="button" class="link" onclick={() => logout()}>Sign out</button></p>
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
