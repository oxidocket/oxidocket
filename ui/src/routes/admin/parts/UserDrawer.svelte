<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Everything an administrator can do to one account.
  import { tick, untrack } from 'svelte';
  import Drawer from '../../../components/Drawer.svelte';
  import Dialog from '../../../components/Dialog.svelte';
  import Button from '../../../components/Button.svelte';
  import Input from '../../../components/Input.svelte';
  import Avatar from '../../../components/Avatar.svelte';
  import Lozenge from '../../../components/Lozenge.svelte';
  import Icon from '../../../components/Icon.svelte';
  import Skeleton from '../../../components/Skeleton.svelte';
  import SecretReveal from './SecretReveal.svelte';
  import Identities from './Identities.svelte';
  import { api, ApiError, itemsOf } from '../../../lib/api.js';
  import { focusFirstInvalid } from '../../../lib/forms.js';
  import { describeAgent, formatDateTime, relativeTime } from '../../../lib/format.js';
  import { copyText } from '../../../lib/clipboard.js';
  import { serverNow } from '../../../lib/clock.js';
  import { isExpired } from '../../../lib/tokenExpiry.js';
  import { session } from '../../../state/session.svelte.js';
  import { toast } from '../../../state/toasts.svelte.js';
  import { explainUserError, lockoutText, ROLE_LABELS, SOURCE_LABELS } from '../lib/users.js';
  import { DEFAULT_MIN_LENGTH, passwordPolicy } from '../../../lib/password.js';
  import { signInSummary } from '../lib/signin.js';
  import { plural } from '../lib/text.js';

  /** @type {{ id: string|null, initial?: any, features: { identities: boolean }, onclose: () => void, onchanged: (u: any) => void }} */
  let { id, initial = null, features, onclose, onchanged } = $props();

  let open = $state(false);
  let user = $state(null);
  // How the account can sign in, from the server (admin user views).
  const ways = $derived(user ? signInSummary(user) : null);
  /** Refetch after a change to how the account signs in (link, unlink, password). */
  function refreshUser() {
    const uid = user?.id;
    if (!uid) return;
    api.get(`/users/${encodeURIComponent(uid)}`).then((u) => user?.id === uid && ((user = u), onchanged(u))).catch(() => {});
  }
  let status = $state('idle');
  /** Inline explanation of the last refused action (e.g. the last-admin guard). */
  let refusal = $state('');

  $effect(() => {
    open = !!id;
    if (!id) return;
    // Keyed on the id only: list updates (after our own changes) must not reset the drawer.
    const first = untrack(() => initial);
    user = first;
    refusal = '';
    lastChange = null;
    status = first ? 'ready' : 'loading';
    const wanted = id;
    api
      .get(`/users/${encodeURIComponent(id)}`)
      .then((u) => wanted === id && ((user = u), (status = 'ready')))
      .catch((e) => wanted === id && !user && (status = e instanceof ApiError && e.status === 404 ? 'missing' : 'error'));
    loadSessions(id);
    loadTokens(id);
    loadProjects(id);
  });

  let minPassword = $state(DEFAULT_MIN_LENGTH);
  $effect(() => {
    passwordPolicy().then((p) => (minPassword = p.minLength));
  });

  const isSelf = $derived(user && session.user?.id === user.id);
  const local = $derived(user?.auth_source === 'local');
  const name = $derived(user ? user.display_name || user.username : '');

  /** PATCH the account; `undo` (the inverse body) adds an Undo button to the toast. */
  async function patchUser(body, done, undo = null) {
    refusal = '';
    lastChange = null;
    const id = user.id;
    try {
      const updated = await api.patch(`/users/${encodeURIComponent(id)}`, body);
      if (user?.id === id) user = updated;
      onchanged(updated);
      if (isSelf) session.user = { ...session.user, ...updated };
      // One Undo, where it can be clicked: the drawer is a modal dialog, so the
      // page behind it (toasts included) is inert while it is open. The toast
      // only confirms. (Move Undo to the toast once toasts render above modals.)
      lastChange = undo ? { text: done, run: () => revert(id, undo) } : null;
      toast.success(done);
      return true;
    } catch (e) {
      // Shown inline at the top of the drawer, where the action was taken.
      refusal = explainUserError(e, 'change this account');
      return false;
    }
  }

  /** @type {{ text: string, run: () => void } | null} */
  let lastChange = $state(null);

  async function revert(id, body) {
    lastChange = null;
    try {
      const restored = await api.patch(`/users/${encodeURIComponent(id)}`, body);
      if (user?.id === id) user = restored;
      onchanged(restored);
      toast.success('Undone');
    } catch (e) {
      toast.error(explainUserError(e, 'undo that'));
    }
  }

  // ---- confirmations
  /** @type {{ title: string, body: string, label: string, danger?: boolean, run: () => Promise<any> } | null} */
  let confirm = $state(null);
  let confirming = $state(false);
  /** Where focus goes when the confirmation closes (null: back to its opener). */
  let returnTo = $state(null);
  async function runConfirm() {
    confirming = true;
    // For a toggle, land on the control's new state (Deactivate -> Reactivate).
    returnTo = confirm.focusAfter ?? null;
    try {
      await confirm.run();
    } finally {
      confirming = false;
      confirm = null;
    }
  }
  function confirmReturnFocus() {
    const target = returnTo ? document.querySelector(returnTo) : null;
    returnTo = null;
    return target;
  }

  function toggleAdmin() {
    if (!user.is_admin) {
      confirm = {
        title: `Make ${name} an administrator?`,
        body: 'Administrators can manage every account, project and server setting, including this one.',
        label: 'Make administrator',
        run: () => patchUser({ is_admin: true }, `${name} is now an administrator`, { is_admin: false }),
      };
    } else {
      confirm = {
        title: isSelf ? 'Remove your own administrator access?' : `Remove ${name}'s administrator access?`,
        body: isSelf ? 'You will lose access to this console as soon as you confirm. Another administrator would have to give it back.' : 'They keep their account and projects, but can no longer administer the server.',
        label: 'Remove administrator',
        danger: true,
        // No undo for yourself: you can't re-promote once you're not an admin.
        run: () => patchUser({ is_admin: false }, `${name} is no longer an administrator`, isSelf ? null : { is_admin: true }),
      };
    }
  }

  function toggleActive() {
    if (!user.is_active) {
      patchUser({ is_active: true }, `${name} can sign on again`);
      return;
    }
    confirm = {
      title: isSelf ? 'Deactivate your own account?' : `Deactivate ${name}?`,
      body: `${isSelf ? 'You' : 'They'} will be signed out everywhere and can't sign on until reactivated. Their issues, comments and history stay as they are.`,
      label: 'Deactivate',
      danger: true,
      focusAfter: '[data-ud="active-toggle"]',
      // Undo reactivates the account; the ended sessions stay ended.
      run: () => patchUser({ is_active: false }, `${name} was deactivated and signed out everywhere`, isSelf ? null : { is_active: true }),
    };
  }

  async function unlock() {
    try {
      await api.post(`/users/${encodeURIComponent(user.id)}/unlock`);
      user = { ...user, lockout: undefined };
      onchanged(user);
      toast.success(`Cleared failed sign-ons for ${name}. They can sign on now.`);
    } catch (e) {
      toast.error(explainUserError(e, 'unlock this account'));
    }
  }

  // ---- API tokens and projects (read-only views, plus revoking a token)
  let tokens = $state([]);
  let tokensStatus = $state('loading');
  function loadTokens(uid) {
    tokensStatus = 'loading';
    api
      .get(`/admin/users/${encodeURIComponent(uid)}/tokens?limit=50`)
      .then((r) => uid === id && ((tokens = itemsOf(r)), (tokensStatus = 'ready')))
      .catch(() => uid === id && (tokensStatus = 'error'));
  }
  async function revokeToken(t) {
    try {
      await api.delete(`/admin/users/${encodeURIComponent(user.id)}/tokens/${encodeURIComponent(t.id)}`);
      tokens = tokens.filter((x) => x.id !== t.id);
      toast.success(`Revoked the token “${t.name}”`);
    } catch (e) {
      toast.error(explainUserError(e, 'revoke the token'));
    }
  }

  let projects = $state([]);
  let projectsStatus = $state('loading');
  function loadProjects(uid) {
    projectsStatus = 'loading';
    api
      .get(`/admin/users/${encodeURIComponent(uid)}/projects?limit=100`)
      .then((r) => uid === id && ((projects = itemsOf(r)), (projectsStatus = 'ready')))
      .catch(() => uid === id && (projectsStatus = 'error'));
  }

  // ---- sign out everywhere
  let signOutOpen = $state(false);
  let alsoTokens = $state(false);
  let signingOut = $state(false);
  /** @type {{ sessions_revoked: number, tokens_revoked: number } | null} */ let signedOut = $state(null);
  async function signOutEverywhere() {
    signingOut = true;
    try {
      signedOut = await api.delete(`/admin/users/${encodeURIComponent(user.id)}/sessions?revoke_tokens=${alsoTokens}`);
      sessions = [];
      if (alsoTokens) tokens = [];
      toast.success(`Signed ${name} out of ${plural(signedOut.sessions_revoked, 'session')}${alsoTokens ? ` and revoked ${plural(signedOut.tokens_revoked, 'API token')}` : ''}.`);
    } catch (e) {
      toast.error(explainUserError(e, 'sign this person out'));
      signOutOpen = false;
    } finally {
      signingOut = false;
    }
  }

  // ---- reset password
  let resetOpen = $state(false);
  let resetMode = $state('generate');
  // Ask them to pick their own at the next sign-in: the default for a
  // generated password (someone else has seen it), optional for a chosen one.
  let requireChange = $state(true);
  let newPassword = $state('');
  let resetErrors = $state({});
  let resetting = $state(false);
  /** @type {any} */ let resetResult = $state(null);
  let copied = $state(false);
  function openReset() {
    resetMode = 'generate';
    requireChange = true;
    newPassword = '';
    resetErrors = {};
    resetResult = null;
    copied = false;
    resetOpen = true;
  }
  async function resetPassword(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    resetting = true;
    resetErrors = {};
    try {
      resetResult = await api.post(`/users/${encodeURIComponent(user.id)}/reset-password`, {
        ...(resetMode === 'set' ? { new_password: newPassword } : {}),
        must_change_password: requireChange,
      });
      refreshUser();
      tokens = [];
      // The form (and its focused button) is gone: focus the one thing to do next.
      if (resetResult.generated_password) tick().then(() => document.querySelector('dialog[open] .adm-secret button')?.focus());
      if (!resetResult.generated_password) {
        toast.success(`Password changed. ${name} was signed out of ${plural(resetResult.sessions_revoked, 'session')}.`);
        resetOpen = false;
      }
      sessions = [];
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        resetErrors = err.fieldErrors;
        focusFirstInvalid(formEl);
      } else {
        toast.error(explainUserError(err, 'reset the password'));
        resetOpen = false;
      }
    } finally {
      resetting = false;
    }
  }

  // Switching between generate and choose resets the default.
  $effect(() => {
    requireChange = resetMode === 'generate';
  });

  // The generated password lives only while the dialog is open.
  $effect(() => {
    if (!resetOpen) {
      resetResult = null;
      newPassword = '';
    }
  });

  // ---- profile edit
  let editing = $state(false);
  let editName = $state('');
  let editEmail = $state('');
  let editErrors = $state({});
  let savingEdit = $state(false);
  function startEdit() {
    editName = user.display_name ?? '';
    editEmail = user.email ?? '';
    editErrors = {};
    editing = true;
  }
  async function saveEdit(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    savingEdit = true;
    editErrors = {};
    try {
      user = await api.patch(`/users/${encodeURIComponent(user.id)}`, { display_name: editName.trim(), email: editEmail.trim() || null });
      onchanged(user);
      editing = false;
      toast.success('Profile saved');
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        editErrors = err.fieldErrors;
        focusFirstInvalid(formEl);
      } else toast.error(explainUserError(err, 'save the profile'));
    } finally {
      savingEdit = false;
    }
  }

  // ---- sessions
  let sessions = $state([]);
  let sessionsStatus = $state('loading');
  function loadSessions(uid) {
    sessionsStatus = 'loading';
    api
      .get(`/admin/sessions?user_id=${encodeURIComponent(uid)}&limit=50`)
      .then((r) => uid === id && ((sessions = itemsOf(r)), (sessionsStatus = 'ready')))
      .catch(() => uid === id && (sessionsStatus = 'error'));
  }
  async function revokeSession(s) {
    try {
      await api.delete(`/admin/sessions/${encodeURIComponent(s.id)}`);
      sessions = sessions.filter((x) => x.id !== s.id);
      toast.success('Session signed out');
    } catch (e) {
      toast.error(e.message);
    }
  }
</script>

<Drawer bind:open title={name || 'User'} {onclose} width={560}>
  {#snippet header()}
    {#if user}<div class="avatar"><Avatar {user} size={44} decorative /></div>{/if}
  {/snippet}
  {#if status === 'loading'}
    <Skeleton lines={6} />
  {:else if status === 'missing'}
    <p class="muted">This account doesn't exist any more.</p>
  {:else if status === 'error' || !user}
    <p class="muted">This account didn't load. Close the panel and try again.</p>
  {:else}
    <div class="ident">
      <span class="mono muted">@{user.username}</span>
      {#if user.is_admin}<Lozenge tone="accent">Admin</Lozenge>{/if}
      {#if !user.is_active}<Lozenge tone="danger">Deactivated</Lozenge>{/if}
      {#if user.lockout}<Lozenge tone="warn">Locked out</Lozenge>{/if}
      {#if user.must_change_password}<Lozenge tone="info">Must change password</Lozenge>{/if}
      {#if isSelf}<Lozenge tone="info">You</Lozenge>{/if}
    </div>

    {#if refusal}
      <div class="adm-note danger refusal" role="alert"><Icon name="alert" size={16} /><span>{refusal}</span></div>
    {/if}
    {#if lastChange}
      <div class="adm-note info refusal undo" role="status">
        <Icon name="check-circle" size={16} />
        <span>{lastChange.text}.</span>
        <Button size="sm" variant="ghost" onclick={lastChange.run}>Undo</Button>
      </div>
    {/if}
    {#if ways?.state === 'none'}
      <div class="adm-note danger refusal nowhere" role="alert">
        <Icon name="alert" size={16} />
        <div>
          {#if local}
            <span>{name} can't sign on: there's no password on the account and no enabled sign-on provider. Set a password, or link an identity at a provider that's on.</span>
            <Button size="sm" variant="primary" icon="key" onclick={openReset}>Set a password</Button>
          {:else}
            <span>{name} can't sign on: their identity is linked to a provider that's off. Turn the provider back on, or unlink the identity below and then set a password.</span>
            <Button size="sm" href="/admin/auth">Go to sign-on providers</Button>
          {/if}
        </div>
      </div>
    {/if}

    <section class="adm-block" aria-labelledby="ud-profile">
      <div class="block-head">
        <h3 id="ud-profile">Profile</h3>
        {#if !editing}<Button size="sm" variant="ghost" onclick={startEdit} aria-label="Edit profile">Edit</Button>{/if}
      </div>
      {#if editing}
        <form class="edit" onsubmit={saveEdit} novalidate>
          <Input label="Display name" bind:value={editName} error={editErrors.display_name} maxlength={100} autofocus />
          <Input label="Email" type="email" bind:value={editEmail} error={editErrors.email} optional />
          <div class="row-actions">
            <Button variant="ghost" onclick={() => (editing = false)}>Cancel</Button>
            <Button variant="primary" type="submit" loading={savingEdit}>Save profile</Button>
          </div>
        </form>
      {:else}
        <dl class="adm-dl">
          <dt>Email</dt><dd>{user.email ?? '–'}</dd>
          <dt>Signs on with</dt>
          <dd>
            {ways ? ways.text : (SOURCE_LABELS[user.auth_source] ?? user.auth_source)}
            {#if ways?.unproven.length}<span class="adm-sub">Not used yet means they haven't signed on through it, so it isn't counted as a way in.</span>{/if}
          </dd>
          <dt>Joined</dt><dd>{formatDateTime(user.created_at)}</dd>
          <dt>Last signed on</dt><dd title={formatDateTime(user.last_login_at)}>{user.last_login_at ? relativeTime(user.last_login_at) : 'Never'}</dd>
          <dt>ID</dt><dd><button type="button" class="copy-id mono" onclick={() => copyText(user.id, 'User ID copied')} title="Copy">{user.id}</button></dd>
        </dl>
      {/if}
    </section>

    <section class="adm-block" aria-labelledby="ud-access">
      <h3 id="ud-access">Access</h3>
      <ul class="acts" role="list">
        <li>
          <div>
            <strong>{user.is_admin ? 'Administrator' : 'Member'}</strong>
            <p>{user.is_admin ? 'Can manage every account, project and server setting.' : 'Works in the projects they belong to. Only administrators manage the server.'}</p>
          </div>
          <Button size="sm" onclick={toggleAdmin}>{user.is_admin ? 'Remove admin' : 'Make admin'}</Button>
        </li>
        <li>
          <div><strong>{user.is_active ? 'Active' : 'Deactivated'}</strong><p>{user.is_active ? 'Can sign on and work.' : "Can't sign on. Their work stays as it is."}</p></div>
          <Button size="sm" variant={user.is_active ? 'secondary' : 'primary'} onclick={toggleActive} data-ud="active-toggle">{user.is_active ? 'Deactivate' : 'Reactivate'}</Button>
        </li>
      </ul>
    </section>

    <section class="adm-block" aria-labelledby="ud-security">
      <h3 id="ud-security">Sign-on and security</h3>
      <ul class="acts" role="list">
        <li>
          {#if isSelf}
            <!-- A reset signs the account out everywhere, this browser included: use the normal flow. -->
            <div><strong>Your password</strong><p>Change it in your own settings, which keeps you signed on here.</p></div>
            <Button size="sm" icon="key" href="/settings/security">Change</Button>
          {:else}
            <div>
              <strong>Reset password</strong>
              <p>{local ? 'Sets a new password and signs them out everywhere. Their API tokens are revoked.' : `Their password is managed by ${SOURCE_LABELS[user.auth_source] ?? user.auth_source}, not here.`}</p>
            </div>
            <Button size="sm" icon="key" disabled={!local} onclick={openReset}>Reset</Button>
          {/if}
        </li>
        <li>
          {#if user.lockout}
            <div class="locked">
              <strong>Locked out</strong>
              <p>{lockoutText(user.lockout, formatDateTime)} Unlocking clears the failed attempts.</p>
            </div>
          {:else}
            <div><strong>Not locked out</strong><p>Too many wrong passwords block sign-on for a while. When that happens you can lift it here.</p></div>
          {/if}
          <Button size="sm" icon="unlock" variant={user.lockout ? 'primary' : 'secondary'} disabled={!user.lockout} onclick={unlock}>Unlock</Button>
        </li>
        <li>
          <div><strong>Sign out everywhere</strong><p>Ends every browser session{isSelf ? ', including this one' : ''}. Optionally revokes API tokens too.</p></div>
          <Button size="sm" icon="log-out" onclick={() => ((signedOut = null), (alsoTokens = false), (signOutOpen = true))}>Sign out</Button>
        </li>
      </ul>
    </section>

    <section class="adm-block" aria-labelledby="ud-sessions">
      <h3 id="ud-sessions">Signed on from</h3>
      {#if sessionsStatus === 'loading'}
        <Skeleton lines={2} />
      {:else if sessionsStatus === 'error'}
        <p class="muted">Sessions didn't load.</p>
      {:else if !sessions.length}
        <p class="muted">Not signed on anywhere right now.</p>
      {:else}
        <ul class="sessions" role="list">
          {#each sessions as s (s.id)}
            {@const agent = describeAgent(s.user_agent ?? '')}
            <li>
              <Icon name={agent.mobile ? 'phone' : agent.browser === 'API client' ? 'api' : 'laptop'} size={16} />
              <div class="grow">
                <span>{agent.browser}{agent.os ? ` on ${agent.os}` : ''}{#if s.current} <Lozenge tone="accent">This browser</Lozenge>{/if}</span>
                <span class="adm-sub">Active {relativeTime(s.last_seen_at)}{s.ip ? ` from ${s.ip}` : ''}</span>
              </div>
              {#if !s.current}<Button size="sm" variant="ghost" onclick={() => revokeSession(s)} aria-label="Sign out of {agent.browser}{agent.os ? ` on ${agent.os}` : ''}">Sign out</Button>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="adm-block" aria-labelledby="ud-tokens">
      <h3 id="ud-tokens">API tokens</h3>
      {#if tokensStatus === 'loading'}
        <Skeleton lines={2} />
      {:else if tokensStatus === 'error'}
        <p class="muted">Tokens didn't load.</p>
      {:else if !tokens.length}
        <p class="muted">No API tokens.</p>
      {:else}
        <ul class="sessions" role="list">
          {#each tokens as t (t.id)}
            <li>
              <Icon name="key" size={16} />
              <div class="grow">
                <span>{t.name} <span class="mono muted">{t.token_prefix}…</span></span>
                <span class="adm-sub">
                  {t.scopes.at(-1) === 'admin' ? 'Admin' : t.scopes.at(-1) === 'write' ? 'Read and write' : 'Read only'} ·
                  {t.last_used_at ? `used ${relativeTime(t.last_used_at)}` : 'never used'}{t.expires_at ? ` · ${isExpired(t, serverNow()) ? 'expired' : 'expires'} ${formatDateTime(t.expires_at)}` : ''}
                </span>
              </div>
              <Button size="sm" variant="ghost" onclick={() => revokeToken(t)} aria-label="Revoke token {t.name}">Revoke</Button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="adm-block" aria-labelledby="ud-projects">
      <h3 id="ud-projects">Projects</h3>
      {#if projectsStatus === 'loading'}
        <Skeleton lines={2} />
      {:else if projectsStatus === 'error'}
        <p class="muted">Projects didn't load.</p>
      {:else if !projects.length}
        <p class="muted">Not a member of any project.</p>
      {:else}
        <ul class="projects" role="list">
          {#each projects as p (p.id)}
            <li class:adm-dim={p.is_archived}>
              <a href="/projects/{encodeURIComponent(p.key)}">{p.name}</a>
              <span class="mono muted">{p.key}</span>
              {#if p.is_archived}<span class="muted">archived</span>{/if}
              <span class="role">{ROLE_LABELS[p.role] ?? p.role}</span>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    {#if features.identities}
      <Identities
        {user}
        self={!!isSelf}
        onchanged={(u) => ((user = { ...user, ...u }), onchanged(user))}
        onsigninmethod={refreshUser}
      />
    {/if}

    <section class="adm-block" aria-labelledby="ud-history">
      <h3 id="ud-history">History</h3>
      <div class="links">
        <a href="/admin/audit?actor={encodeURIComponent(user.username)}">What {isSelf ? 'you' : 'they'} did</a>
        <a href="/admin/audit?target_id={encodeURIComponent(user.id)}">Changes to this account</a>
      </div>
    </section>
  {/if}
</Drawer>

<Dialog open={!!confirm} onclose={() => (confirm = null)} title={confirm?.title ?? ''} size="sm" returnFocus={confirmReturnFocus}>
  <p class="muted">{confirm?.body}</p>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirm = null)}>Cancel</Button>
    <Button variant={confirm?.danger ? 'danger' : 'primary'} loading={confirming} onclick={runConfirm}>{confirm?.label}</Button>
  {/snippet}
</Dialog>

<Dialog bind:open={signOutOpen} size="sm" title={signedOut ? `${name} is signed out` : `Sign ${name} out everywhere?`}>
  {#if signedOut}
    <p>
      Ended <strong>{plural(signedOut.sessions_revoked, 'session')}</strong>{#if alsoTokens}{' '}and revoked <strong>{plural(signedOut.tokens_revoked, 'API token')}</strong>{/if}.
    </p>
    {#if isSelf}<p class="muted">That includes this browser, so you'll be asked to sign on again.</p>{/if}
  {:else}
    <p class="muted">Every browser session ends straight away{isSelf ? ', including this one' : ''}. They can sign on again unless you also deactivate the account.</p>
    <label class="check"><input type="checkbox" bind:checked={alsoTokens} /> Also revoke their API tokens</label>
  {/if}
  {#snippet footer()}
    {#if signedOut}
      <Button variant="primary" onclick={() => (signOutOpen = false)}>Done</Button>
    {:else}
      <Button variant="ghost" onclick={() => (signOutOpen = false)}>Cancel</Button>
      <Button variant="danger" loading={signingOut} onclick={signOutEverywhere}>Sign out everywhere</Button>
    {/if}
  {/snippet}
</Dialog>

<Dialog bind:open={resetOpen} title={resetResult?.generated_password ? `New password for ${name}` : `Reset ${name}'s password`} dismissible={!resetResult?.generated_password}>
  {#if resetResult?.generated_password}
    <div class="done">
      <SecretReveal secret={resetResult.generated_password} bind:copied />
      <p class="muted">Signed out of {plural(resetResult.sessions_revoked, 'session')}; {plural(resetResult.tokens_revoked, 'API token')} revoked.{requireChange ? ' They’ll choose their own password when they sign on.' : ''}</p>
    </div>
  {:else}
    <form id="reset-pw" class="reset" onsubmit={resetPassword} novalidate>
      <p class="muted">They'll be signed out everywhere, their API tokens are revoked and any sign-on lockout is cleared.</p>
      <div class="choices" role="radiogroup" aria-label="New password">
        <label class="opt" class:on={resetMode === 'generate'}>
          <input type="radio" name="reset-mode" value="generate" bind:group={resetMode} />
          <span><strong>Generate a strong password</strong><span class="muted">Shown to you once, to pass on.</span></span>
        </label>
        <label class="opt" class:on={resetMode === 'set'}>
          <input type="radio" name="reset-mode" value="set" bind:group={resetMode} />
          <span><strong>Choose one</strong><span class="muted">Type the new password yourself.</span></span>
        </label>
      </div>
      {#if resetMode === 'set'}
        <Input label="New password" type="password" bind:value={newPassword} error={resetErrors.new_password} autocomplete="new-password" hint="At least {minPassword} characters." />
      {/if}
      <label class="check"><input type="checkbox" bind:checked={requireChange} /> Ask them to choose a new password when they next sign on</label>
    </form>
  {/if}
  {#snippet footer()}
    {#if resetResult?.generated_password}
      <Button variant="primary" onclick={() => (resetOpen = false)}>{copied ? 'Done' : "I've saved it"}</Button>
    {:else}
      <Button variant="ghost" onclick={() => (resetOpen = false)}>Cancel</Button>
      <Button variant="danger" type="submit" form="reset-pw" loading={resetting}>Reset password</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .avatar {
    margin-bottom: var(--space-2);
  }
  .ident {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin: calc(var(--space-2) * -1) 0 var(--space-5);
  }
  .refusal {
    margin-bottom: var(--space-4);
  }
  .undo {
    align-items: center;
  }
  .undo span {
    flex: 1;
  }
  .nowhere > div {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }
  .block-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-3);
  }
  .block-head h3 {
    margin: 0;
  }
  .edit {
    display: grid;
    gap: var(--space-3);
  }
  .row-actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  .copy-id {
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    cursor: copy;
    text-align: left;
    overflow-wrap: anywhere;
  }
  .copy-id:hover {
    color: var(--accent);
  }
  .acts,
  .sessions {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .acts li,
  .sessions li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
  }
  .acts li + li,
  .sessions li + li {
    border-top: 1px solid var(--border);
  }
  .acts li > div {
    flex: 1;
    min-width: 0;
  }
  .acts p {
    color: var(--text-muted);
    font-size: var(--text-sm);
    margin-top: 2px;
  }
  .sessions .grow {
    flex: 1;
    min-width: 0;
    display: grid;
  }
  .acts .locked strong {
    color: var(--warn);
  }
  .projects {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .projects li {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .projects .role {
    margin-left: auto;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .links {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-3);
    font-weight: var(--weight-medium);
  }
  .check input {
    accent-color: var(--accent-solid);
  }
  .reset,
  .done {
    display: grid;
    gap: var(--space-4);
  }
  .choices {
    display: grid;
    gap: var(--space-2);
  }
  .opt {
    display: flex;
    gap: var(--space-2-5);
    padding: var(--space-2-5) var(--space-3);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    cursor: pointer;
  }
  .opt.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .opt input {
    margin-top: 3px;
    accent-color: var(--accent-solid);
  }
  .opt > span {
    display: grid;
  }
  .opt .muted {
    font-size: var(--text-sm);
  }
</style>
