<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Button from '../../components/Button.svelte';
  import Input from '../../components/Input.svelte';
  import Avatar from '../../components/Avatar.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import { api, ApiError } from '../../lib/api.js';
  import { focusFirstInvalid } from '../../lib/forms.js';
  import { formatDate, isSafeUrl } from '../../lib/format.js';
  import { session, updateUser } from '../../state/session.svelte.js';
  import { saved as confirmSaved, toast } from '../../state/toasts.svelte.js';
  import PausedNote from '../../components/PausedNote.svelte';
  import { writesPaused } from '../../state/instance.svelte.js';

  const SOURCE = { local: 'Password sign-in', ldap: 'Directory (LDAP)', oidc: 'Single sign-on (OIDC)', saml: 'Single sign-on (SAML)' };

  const initial = () => ({ display_name: session.user?.display_name ?? '', email: session.user?.email ?? '', avatar_url: session.user?.avatar_url ?? '' });
  let form = $state(initial());
  let saved = $state(initial());
  let errors = $state({});
  let busy = $state(false);
  const dirty = $derived(JSON.stringify(form) !== JSON.stringify(saved));
  const managed = $derived(session.user?.auth_source && session.user.auth_source !== 'local');
  const preview = $derived({ ...session.user, display_name: form.display_name || session.user?.username, avatar_url: form.avatar_url || null });

  async function submit(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    errors = {};
    const avatar = form.avatar_url.trim();
    if (avatar && !isSafeUrl(avatar)) {
      errors = { avatar_url: ['Use an https:// address.'] };
      return focusFirstInvalid(formEl);
    }
    busy = true;
    try {
      const body = {};
      for (const k of Object.keys(form)) if (form[k] !== saved[k]) body[k] = k === 'avatar_url' && !form[k] ? null : form[k].trim();
      const me = await api.patch('/me', body);
      updateUser(me);
      form = initial();
      saved = initial();
      confirmSaved('Profile');
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors;
        focusFirstInvalid(formEl);
      }
      else toast.error(err.message);
    } finally {
      busy = false;
    }
  }
</script>

<section class="panel card" aria-labelledby="profile-title">
  <h2 id="profile-title">Profile</h2>
  <p class="lede">How you appear to teammates on issues, comments and boards.</p>

  <div class="identity">
    <Avatar user={preview} size={56} />
    <div>
      <strong>{preview.display_name}</strong>
      <span class="mono muted">@{session.user?.username}</span>
    </div>
    <div class="meta">
      <Lozenge tone="neutral">{SOURCE[session.user?.auth_source] ?? 'Account'}</Lozenge>
      {#if session.user?.is_admin}<Lozenge tone="accent">Administrator</Lozenge>{/if}
    </div>
  </div>

  <form onsubmit={submit} novalidate>
    <div class="grid">
      <Input label="Display name" bind:value={form.display_name} error={errors.display_name} autocomplete="name" maxlength={100} />
      <Input
        label="Email"
        type="email"
        bind:value={form.email}
        error={errors.email}
        autocomplete="email"
        hint={managed ? 'Managed by your sign-in provider.' : 'You can sign in with it instead of your username. OxiDocket doesn’t send email.'}
        readonly={managed}
      />
      <Input label="Avatar image URL" type="url" bind:value={form.avatar_url} error={errors.avatar_url} optional placeholder="https://…" hint="Leave empty to use your initials." class="span" />
    </div>
    <p class="since muted">Member since {formatDate(session.user?.created_at)}</p>
    <div class="actions">
      <PausedNote />
      <Button variant="ghost" disabled={!dirty || busy} onclick={() => ((form = { ...saved }), (errors = {}))}>Discard</Button>
      <Button variant="primary" type="submit" disabled={!dirty || writesPaused()} loading={busy}>Save profile</Button>
    </div>
  </form>
</section>

<style>
  .identity {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4);
    margin-bottom: var(--space-5);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    flex-wrap: wrap;
  }
  .identity > div:nth-child(2) {
    display: grid;
    flex: 1;
  }
  .identity strong {
    font-family: var(--font-display);
    font-size: var(--text-lg);
  }
  .meta {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-4);
  }
  .grid :global(.span) {
    grid-column: 1 / -1;
  }
  .since {
    margin-top: var(--space-4);
    font-size: var(--text-sm);
  }
  @media (max-width: 640px) {
    .grid {
      grid-template-columns: 1fr;
    }
  }
</style>
