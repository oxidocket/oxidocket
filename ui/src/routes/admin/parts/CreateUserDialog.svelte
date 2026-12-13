<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Create an account. Leave the password to the server and it generates a
  // strong one, shown here once.
  import { tick } from 'svelte';
  import Dialog from '../../../components/Dialog.svelte';
  import Button from '../../../components/Button.svelte';
  import Input from '../../../components/Input.svelte';
  import SecretReveal from './SecretReveal.svelte';
  import { api, ApiError } from '../../../lib/api.js';
  import { focusFirstInvalid, submitOnModEnter } from '../../../lib/forms.js';
  import { toast } from '../../../state/toasts.svelte.js';
  import { DEFAULT_MIN_LENGTH, passwordPolicy } from '../../../lib/password.js';

  /** @type {{ open?: boolean, oncreated: (u: any) => void, onopen: (u: any) => void }} */
  let { open = $bindable(false), oncreated, onopen } = $props();

  let username = $state('');
  let displayName = $state('');
  let email = $state('');
  let isAdmin = $state(false);
  let mode = $state('generate');
  let password = $state('');
  // Ask them to pick their own at the first sign-in: the default for a
  // generated password (you have seen it), optional for a chosen one.
  let requireChange = $state(true);
  $effect(() => {
    requireChange = mode === 'generate';
  });
  let minPassword = $state(DEFAULT_MIN_LENGTH);
  $effect(() => {
    passwordPolicy().then((p) => (minPassword = p.minLength));
  });
  let errors = $state({});
  let busy = $state(false);
  /** @type {any} */ let created = $state(null);
  let copied = $state(false);

  $effect(() => {
    // The generated password lives only while the dialog is open.
    if (!open) {
      created = null;
      password = '';
      return;
    }
    username = displayName = email = password = '';
    isAdmin = false;
    mode = 'generate';
    errors = {};
    created = null;
    copied = false;
  });

  async function submit(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    busy = true;
    errors = {};
    try {
      const body = { username: username.trim(), display_name: displayName.trim() || null, email: email.trim() || null, is_admin: isAdmin, must_change_password: requireChange };
      if (mode === 'set') body.password = password;
      const { generated_password, ...user } = await api.post('/users', body);
      oncreated(user);
      if (generated_password) {
        created = { user, password: generated_password };
        tick().then(() => document.querySelector('dialog[open] .adm-secret button')?.focus());
      } else {
        open = false;
        toast.success(`Created ${user.display_name || user.username}`);
        onopen(user);
      }
    } catch (err) {
      if (err instanceof ApiError && (err.status === 422 || err.status === 409)) {
        errors = err.status === 409 ? { username: [err.problem?.detail ?? 'is already taken'] } : err.fieldErrors;
        focusFirstInvalid(formEl);
      } else toast.error(err.message);
    } finally {
      busy = false;
    }
  }

  function finish() {
    const u = created?.user;
    open = false;
    if (u) onopen(u);
  }
</script>

<Dialog bind:open title={created ? `Password for ${created.user.display_name || created.user.username}` : 'Create user'} description={created ? undefined : 'They can change their name, email and password after signing on.'} dismissible={!created}>
  {#if created}
    <SecretReveal secret={created.password} bind:copied note="This is the only time the password is shown. Send it to them over a channel you trust. {created.user.must_change_password ? 'They’ll choose their own when they first sign on.' : 'They can change it after signing on.'}" />
    <p class="muted signin">They sign on as <strong class="mono">{created.user.username}</strong>.</p>
  {:else}
    <form id="create-user" class="form" onsubmit={submit} {@attach submitOnModEnter} novalidate>
      <Input label="Username" bind:value={username} error={errors.username} autocomplete="off" autocapitalize="none" spellcheck="false" maxlength={64} required autofocus hint="Letters, digits, dots, dashes and underscores." />
      <div class="two">
        <Input label="Display name" bind:value={displayName} error={errors.display_name} optional maxlength={100} />
        <Input label="Email" type="email" bind:value={email} error={errors.email} optional />
      </div>
      <fieldset>
        <legend>Password</legend>
        <div class="seg">
          <label class:on={mode === 'generate'}><input type="radio" name="pw-mode" value="generate" bind:group={mode} /> Generate one</label>
          <label class:on={mode === 'set'}><input type="radio" name="pw-mode" value="set" bind:group={mode} /> Choose one</label>
        </div>
        {#if mode === 'set'}
          <Input label="Password" hideLabel type="password" bind:value={password} error={errors.password} autocomplete="new-password" hint="At least {minPassword} characters." />
        {:else}
          <p class="muted hint">A strong password is generated and shown to you once.</p>
        {/if}
        <label class="check"><input type="checkbox" bind:checked={requireChange} /> <span>Ask them to choose a new password when they first sign on</span></label>
      </fieldset>
      <label class="check"><input type="checkbox" bind:checked={isAdmin} /> <span><strong>Administrator</strong> <span class="muted">Can manage users and server settings.</span></span></label>
    </form>
  {/if}
  {#snippet footer()}
    {#if created}
      <Button variant="primary" onclick={finish}>{copied ? 'Done' : "I've saved it"}</Button>
    {:else}
      <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
      <Button variant="primary" type="submit" form="create-user" loading={busy}>Create user</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .two {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3);
  }
  fieldset {
    display: grid;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    font-weight: var(--weight-medium);
    margin-bottom: var(--space-1-5);
    padding: 0;
  }
  .seg {
    display: inline-flex;
    width: fit-content;
    padding: 2px;
    border-radius: var(--radius-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
  }
  .seg label {
    position: relative;
    padding: var(--space-1) var(--space-3);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  .seg input {
    position: absolute;
    opacity: 0;
  }
  .seg label.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-1);
  }
  .seg label:has(input:focus-visible) {
    outline: 2px solid var(--focus);
  }
  .hint {
    font-size: var(--text-sm);
  }
  .check {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
  }
  .check input {
    margin-top: 4px;
    accent-color: var(--accent-solid);
  }
  .signin {
    margin-top: var(--space-3);
  }
  @media (max-width: 560px) {
    .two {
      grid-template-columns: 1fr;
    }
  }
</style>
