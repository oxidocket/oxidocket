<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The form in which people create their own account: sign-up and accepting
  // an invitation. The page supplies the email field and sends the request.
  import { untrack } from 'svelte';
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';
  import Input from './Input.svelte';
  import NewPassword from './NewPassword.svelte';
  import { ApiError } from '../lib/api.js';
  import { focusFirstInvalid } from '../lib/forms.js';
  import { newPasswordErrors } from '../lib/password.js';

  /**
   * `create` sends the account; the form shows the field errors it throws
   * (422) and passes other refusals to `refused`, which returns the text to
   * show ('' when the page itself shows something else).
   * `emailField` is given the errors of the email, `emailErrors` checks it.
   * @type {{ min: number, email?: string, emailField: import('svelte').Snippet<[string[] | undefined]>,
   *   emailErrors?: () => string[], refused: (err: any) => string,
   *   create: (account: { username: string, password: string, display_name: string | null }) => Promise<void> }}
   */
  let { min, email = '', emailField, emailErrors = () => [], refused, create } = $props();

  let username = $state('');
  let displayName = $state('');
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
    const wrongEmail = emailErrors();
    if (wrongEmail.length) e.email = wrongEmail;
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
      await create({ username: username.trim(), password, display_name: displayName.trim() || null });
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        focusFirstInvalid(formEl);
      } else {
        formError = refused(err);
      }
    } finally {
      busy = false;
    }
  }
</script>

<form class="auth-form" onsubmit={submit} novalidate>
  <Input label="Username" bind:value={username} error={errors.username} autocomplete="username" autocapitalize="none" spellcheck="false" maxlength={64} required autofocus hint="Letters, digits, dots, dashes and underscores." />
  <Input label="Display name" bind:value={displayName} error={errors.display_name} autocomplete="name" maxlength={100} optional />
  {@render emailField(errors.email)}
  <NewPassword bind:value={password} bind:confirm label="Password" {min} errors={{ new_password: errors.password ?? errors.new_password, confirm: errors.confirm }} />

  {#if formError}
    <p class="auth-error" role="alert"><Icon name="alert" size={16} />{formError}</p>
  {/if}

  <Button type="submit" variant="primary" size="lg" block loading={busy}>{busy ? 'Creating your account…' : 'Create account'}</Button>
</form>
