<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Button from '../../components/Button.svelte';
  import Input from '../../components/Input.svelte';
  import NewPassword from '../../components/NewPassword.svelte';
  import { DEFAULT_MIN_LENGTH, newPasswordErrors, passwordPolicy } from '../../lib/password.js';
  import Icon from '../../components/Icon.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import { api, ApiError, itemsOf } from '../../lib/api.js';
  import { focusFirstInvalid } from '../../lib/forms.js';
  import { describeAgent, formatDateTime, relativeTime } from '../../lib/format.js';
  import { session } from '../../state/session.svelte.js';
  import { saved, toast } from '../../state/toasts.svelte.js';
  import { loadTokens } from '../../state/tokens.svelte.js';
  import PausedNote from '../../components/PausedNote.svelte';
  import { writesPaused, WRITES_PAUSED } from '../../state/instance.svelte.js';

  // The server's minimum (until it answers, the usual default).
  let MIN = $state(DEFAULT_MIN_LENGTH);
  $effect(() => {
    passwordPolicy().then((p) => (MIN = p.minLength));
  });
  const managed = $derived(session.user?.auth_source && session.user.auth_source !== 'local');

  // ---- password
  let current = $state('');
  let next = $state('');
  let confirm = $state('');
  let revokeTokens = $state(false);
  let errors = $state({});
  let busy = $state(false);

  async function changePassword(e) {
    e.preventDefault();
    const formEl = e.currentTarget;
    errors = newPasswordErrors(next, confirm, MIN);
    if (!current) errors.current_password = ['Enter your current password.'];
    if (Object.keys(errors).length) return focusFirstInvalid(formEl);
    busy = true;
    try {
      // auth: false so a rejected current password (401/403) isn't mistaken
      // for an expired session and doesn't sign the user out.
      await api.post('/me/password', { current_password: current, new_password: next, revoke_tokens: revokeTokens }, { auth: false });
      saved('Password', { verb: 'changed', detail: revokeTokens ? 'Your other sessions were signed out and your API tokens revoked.' : 'Your other sessions were signed out.' });
      current = next = confirm = '';
      if (revokeTokens) loadTokens({ force: true });
      revokeTokens = false;
      loadSessions();
    } catch (err) {
      if (err instanceof ApiError && [401, 403, 422].includes(err.status)) {
        errors = err.status === 422 ? err.fieldErrors : { current_password: ['That is not your current password.'] };
        focusFirstInvalid(formEl);
      } else toast.error(err.message);
    } finally {
      busy = false;
    }
  }

  // ---- sessions (provisional endpoint; degrade gracefully when absent)
  let sessions = $state([]);
  let sessionsStatus = $state('loading');
  let revoking = $state(null);

  function loadSessions() {
    api
      .get('/me/sessions')
      .then((s) => {
        sessions = itemsOf(s).sort((a, b) => Number(b.current) - Number(a.current) || (b.last_seen_at ?? '').localeCompare(a.last_seen_at ?? ''));
        sessionsStatus = 'ready';
      })
      .catch((e) => (sessionsStatus = e instanceof ApiError && (e.status === 404 || e.status === 405) ? 'unsupported' : 'error'));
  }
  $effect(loadSessions);

  async function revoke(s) {
    revoking = s.id;
    try {
      await api.delete(`/me/sessions/${encodeURIComponent(s.id)}`);
      sessions = sessions.filter((x) => x.id !== s.id);
      saved('Session', { verb: 'signed out' });
    } catch (e) {
      toast.error(e.message);
    } finally {
      revoking = null;
    }
  }
</script>

<section class="panel card" aria-labelledby="pw-title">
  <h2 id="pw-title">Password</h2>
  {#if managed}
    <p class="lede">You sign on through your organization, so your password is managed there.</p>
  {:else}
    <p class="lede">Changing your password signs you out everywhere except this browser.</p>
    <form onsubmit={changePassword} novalidate>
      <input type="text" name="username" autocomplete="username" value={session.user?.username ?? ''} hidden readonly />
      <div class="grid">
        <Input label="Current password" type="password" bind:value={current} error={errors.current_password} autocomplete="current-password" class="span" />
        <div class="span"><NewPassword bind:value={next} bind:confirm min={MIN} {errors} /></div>
        <label class="check span"><input type="checkbox" bind:checked={revokeTokens} /> Also revoke all my API tokens</label>
      </div>
      <div class="actions">
        <PausedNote />
        <Button variant="primary" type="submit" loading={busy} disabled={writesPaused()}>Change password</Button>
      </div>
    </form>
  {/if}
</section>

<section class="panel card" aria-labelledby="sessions-title">
  <h2 id="sessions-title">Where you're signed on</h2>
  <p class="lede">Sign out of devices you don't recognize or no longer use.</p>

  {#if sessionsStatus === 'loading'}
    <div class="list">{#each { length: 2 } as _}<div class="row"><Skeleton width="36px" height="36px" radius="10px" /><div class="grow"><Skeleton width="40%" /><div style="height:6px"></div><Skeleton width="60%" /></div></div>{/each}</div>
  {:else if sessionsStatus === 'unsupported'}
    <EmptyState compact icon="laptop" title="Session list isn't available yet">This server doesn't list sessions yet. Changing your password still signs out your other sessions.</EmptyState>
  {:else if sessionsStatus === 'error'}
    <EmptyState compact icon="alert" title="Sessions didn't load">
      {#snippet actions()}<Button size="sm" icon="refresh" onclick={() => ((sessionsStatus = 'loading'), loadSessions())}>Try again</Button>{/snippet}
    </EmptyState>
  {:else}
    <ul class="list" role="list">
      {#each sessions as s (s.id)}
        {@const agent = describeAgent(s.user_agent ?? '')}
        <li class="row">
          <span class="device"><Icon name={agent.mobile ? 'phone' : agent.browser === 'API client' ? 'api' : 'laptop'} size={18} /></span>
          <div class="grow">
            <div class="what">
              <strong>{agent.browser}{agent.os ? ` on ${agent.os}` : ''}</strong>
              {#if s.current}<Lozenge tone="accent">This browser</Lozenge>{/if}
            </div>
            <div class="when muted">
              <span title={formatDateTime(s.last_seen_at)}>Active {relativeTime(s.last_seen_at)}</span>
              <span>Signed on {formatDateTime(s.created_at)}</span>
              {#if s.ip}<span>from <span class="mono">{s.ip}</span></span>{/if}
            </div>
          </div>
          {#if !s.current}
            <Button size="sm" loading={revoking === s.id} disabled={writesPaused()} title={writesPaused() ? WRITES_PAUSED : undefined} onclick={() => revoke(s)}>Sign out</Button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-4);
    align-items: start;
  }
  .grid :global(.span) {
    grid-column: 1 / -1;
    max-width: calc(50% - var(--space-2));
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
    color: var(--text-muted);
    cursor: pointer;
    width: fit-content;
  }
  .check input {
    accent-color: var(--accent-solid);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-3) 0;
    border-top: 1px solid var(--border);
  }
  .row:first-child {
    border-top: 0;
  }
  .device {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    border-radius: var(--radius-md);
    background: var(--surface-2);
    color: var(--text-muted);
    flex: none;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .what {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .what strong {
    font-weight: var(--weight-semibold);
  }
  .when {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-4);
    font-size: var(--text-sm);
  }
  @media (max-width: 640px) {
    .grid {
      grid-template-columns: 1fr;
    }
    .grid :global(.span) {
      max-width: none;
    }
  }
</style>
