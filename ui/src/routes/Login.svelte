<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Logo from '../components/Logo.svelte';
  import Button from '../components/Button.svelte';
  import Input from '../components/Input.svelte';
  import Icon from '../components/Icon.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { isSafeUrl } from '../lib/format.js';
  import { safeRedirect } from '../lib/router.js';
  import { nav } from '../state/nav.svelte.js';
  import { login, session } from '../state/session.svelte.js';
  import InstanceBanner from '../components/InstanceBanner.svelte';
  import SsoError from '../components/SsoError.svelte';
  import LoginExtras from './login/LoginExtras.svelte';
  import { instance, loadInstance, DEFAULT_NAME } from '../state/instance.svelte.js';

  $effect(() => {
    loadInstance();
  });

  /** @type {Array<{ id: string, kind: string, name: string, login_url?: string }>} */
  let providers = $state([]);
  let username = $state('');
  let password = $state('');
  let method = $state('local');
  let busy = $state(false);
  let slowSignIn = $state(false);
  let error = $state('');
  let showPassword = $state(false);


  // GET /auth/providers is optional: if the server doesn't offer it (404) or it
  // fails, we fall back to the local username and password form.
  $effect(() => {
    api
      .get('/auth/providers', { auth: false })
      .then((list) => (providers = Array.isArray(list) ? list : []))
      .catch(() => (providers = []));
  });

  const redirects = $derived(providers.filter((p) => (p.kind === 'oidc' || p.kind === 'saml') && isSafeUrl(p.login_url, { allowHttp: true })));
  /** Back to the page someone was on. */
  const andBack = (url) => `${url}${url.includes('?') ? '&' : '?'}return_to=${encodeURIComponent(safeRedirect(nav.query.next))}`;
  const ldap = $derived(providers.filter((p) => p.kind === 'ldap'));
  const hasLocal = $derived(!providers.length || providers.some((p) => p.kind === 'local'));
  const methods = $derived([...(hasLocal ? [{ id: 'local', name: providers.find((p) => p.kind === 'local')?.name ?? 'Password sign-on' }] : []), ...ldap.map((p) => ({ id: p.id, name: p.name }))]);
  const showForm = $derived(methods.length > 0);

  $effect(() => {
    if (methods.length && !methods.some((m) => m.id === method)) method = methods[0].id;
  });

  async function submit(e) {
    e.preventDefault();
    if (!username.trim() || !password) {
      error = 'Enter your username and password.';
      return;
    }
    busy = true;
    // The server deliberately slows sign-in for accounts under attack (up to
    // ~4s); say so rather than leaving a silent spinner.
    const slow = setTimeout(() => (slowSignIn = true), 1500);
    error = '';
    try {
      await login(username.trim(), password, method === 'local' ? null : method);
    } catch (err) {
      error =
        err instanceof ApiError && err.status === 401
          ? 'Incorrect username or password.'
          : err instanceof ApiError && err.status === 429
            ? err.problem?.detail || 'Too many attempts. Wait a minute, then try again.'
            : err.message;
      password = '';
    } finally {
      busy = false;
      clearTimeout(slow);
      slowSignIn = false;
    }
  }

  const mock = import.meta.env.DEV && import.meta.env.VITE_MOCK === '1';
</script>

<div class="login">
  <div class="backdrop" aria-hidden="true"></div>
  <main class="card">
    <Logo size={34} stamp name={instance.name} src={instance.logo_url} />
    <div class="intro">
      <h1>Sign on</h1>
      <p>{instance.name === DEFAULT_NAME ? 'Pick up where your team left off.' : `Pick up where your team left off in ${instance.name}.`}</p>
    </div>

    {#if instance.banner?.message}<InstanceBanner preview banner={instance.banner} />{/if}

    {#if instance.maintenance?.enabled}
      <div class="notice maint" role="status"><Icon name="wrench" size={16} /> {instance.maintenance.message || 'Maintenance in progress. You can sign on and read; changes are paused for now.'}</div>
    {/if}

    <SsoError />

    {#if session.expired}
      <div class="notice" role="status"><Icon name="clock" size={16} /> Your session ended. Sign on again to continue.</div>
    {/if}

    {#if redirects.length}
      <div class="sso">
        {#each redirects as p (p.id)}
          <Button href={andBack(p.login_url)} size="lg" block icon={p.kind === 'saml' ? 'shield' : 'globe'} data-native>Continue with {p.name}</Button>
        {/each}
      </div>
      {#if showForm}<div class="divider"><span>or</span></div>{/if}
    {/if}

    {#if showForm}
      <form onsubmit={submit} novalidate>
        {#if methods.length > 1}
          <div class="methods" role="radiogroup" aria-label="Account type">
            {#each methods as m (m.id)}
              <label class="method" class:on={method === m.id}>
                <input type="radio" name="method" value={m.id} bind:group={method} />
                {m.name}
              </label>
            {/each}
          </div>
        {/if}

        <Input label="Username or email" bind:value={username} autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus />
        <div class="pw">
          <Input label="Password" type={showPassword ? 'text' : 'password'} bind:value={password} autocomplete="current-password" required />
          <button type="button" class="reveal" aria-label={showPassword ? 'Hide password' : 'Show password'} aria-pressed={showPassword} onclick={() => (showPassword = !showPassword)}>
            <Icon name={showPassword ? 'eye-off' : 'eye'} size={16} />
          </button>
        </div>

        {#if error}
          <p class="error" role="alert"><Icon name="alert" size={16} />{error}</p>
        {/if}

        <Button type="submit" variant="primary" size="lg" block loading={busy}>{busy ? 'Signing on…' : 'Sign on'}</Button>
        {#if slowSignIn}<p class="slow" role="status">Still checking. This can take a few seconds.</p>{/if}
      </form>
    {/if}

    <LoginExtras />

    {#if mock}
      <p class="mock">Development mock: sign on as <code>ada</code> / <code>oxidocket</code>.</p>
    {/if}
  </main>
</div>

<style>
  .login {
    position: relative;
    display: grid;
    place-items: center;
    min-height: 100dvh;
    padding: var(--space-6) var(--space-4);
    overflow: hidden;
  }
  /* Docket paper: a faint perforation grid that fades out from the top. */
  .backdrop {
    position: absolute;
    inset: 0;
    background-image: radial-gradient(circle at 1px 1px, color-mix(in srgb, var(--accent) 30%, transparent) 1px, transparent 0);
    background-size: 22px 22px;
    mask-image: radial-gradient(ellipse 70% 55% at 50% 0%, #000 10%, transparent 75%);
    pointer-events: none;
  }
  .card {
    position: relative;
    display: grid;
    gap: var(--space-5);
    width: min(400px, 100%);
    padding: var(--space-8);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-xl);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
  }
  .intro h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .intro p {
    color: var(--text-muted);
    margin-top: var(--space-1);
  }
  .notice {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--info-soft);
    color: var(--info);
    font-weight: var(--weight-medium);
  }
  .notice.maint {
    align-items: flex-start;
    background: var(--warn-soft);
    color: var(--warn);
  }
  .notice :global(.icon) {
    flex: none;
    margin-top: 3px;
  }
  .sso {
    display: grid;
    gap: var(--space-2);
  }
  .divider {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .divider::before,
  .divider::after {
    content: '';
    flex: 1;
    height: 1px;
    background: var(--border);
  }
  form {
    display: grid;
    gap: var(--space-4);
  }
  .methods {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: 1fr;
    padding: 3px;
    border-radius: var(--radius-md);
    background: var(--surface-2);
    border: 1px solid var(--border);
  }
  .method {
    position: relative;
    display: grid;
    place-items: center;
    height: 30px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    cursor: pointer;
    text-align: center;
    transition:
      background-color var(--dur-2) var(--ease-out),
      color var(--dur-2) var(--ease-out);
  }
  .method input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  .method.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-1);
  }
  .method:has(input:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .pw {
    position: relative;
  }
  .pw :global(input.control) {
    padding-right: 40px;
  }
  .reveal {
    position: absolute;
    right: 4px;
    bottom: 4px;
    display: grid;
    place-items: center;
    width: 28px;
    height: 26px;
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .reveal:hover {
    color: var(--text);
    background: var(--surface-3);
  }
  .error {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-weight: var(--weight-medium);
  }
  .slow {
    margin-top: calc(var(--space-2) * -1);
    font-size: var(--text-sm);
    color: var(--text-muted);
    text-align: center;
  }
  .mock {
    font-size: var(--text-sm);
    color: var(--text-muted);
    text-align: center;
  }
  @media (max-width: 480px) {
    .card {
      padding: var(--space-6) var(--space-5);
    }
  }
</style>
