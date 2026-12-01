<script>
  // Sign-in: password sign-in on or off, and single sign-on providers (LDAP,
  // OpenID Connect, SAML). Feature-detected: servers without SSO show an
  // explanation instead.
  //
  // Lock-out safety: turning a provider off or deleting it first asks the
  // server who would be affected (GET …/impact) and shows the counts; the
  // server refuses (409) a change that would lock out every administrator.
  import Button from '../../components/Button.svelte';
  import Dialog from '../../components/Dialog.svelte';
  import Icon from '../../components/Icon.svelte';
  import IconButton from '../../components/IconButton.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import ProviderEditor from './parts/ProviderEditor.svelte';
  import { api, itemsOf } from '../../lib/api.js';
  import { copyText } from '../../lib/clipboard.js';
  import { relativeTime, formatDateTime } from '../../lib/format.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { sentence, SOURCE_LABELS } from './lib/users.js';
  import { plural } from './lib/text.js';

  /** @type {{ features: { authProviders: boolean, authSettings?: boolean, providerImpact?: boolean } }} */
  let { features } = $props();

  let providers = $state([]);
  let status = $state('loading');
  let busy = $state('');

  const byPosition = (list) => [...list].sort((a, b) => (a.position ?? 0) - (b.position ?? 0) || a.name.localeCompare(b.name));
  function load() {
    api
      .get('/admin/auth-providers')
      .then((r) => ((providers = byPosition(itemsOf(r))), (status = 'ready')))
      .catch(() => (status = 'error'));
  }
  $effect(() => {
    if (features.authProviders) load();
  });

  // ---- password sign-in
  let auth = $state(null);
  let authBusy = $state(false);
  let authRefusal = $state('');
  let confirmLocalOff = $state(false);
  $effect(() => {
    if (features.authSettings) api.get('/admin/auth-settings').then((s) => (auth = s)).catch(() => {});
  });
  // Before password sign-in goes off: how many administrators could still
  // sign in (through a provider)? The server only checks that a provider is on.
  /** @type {number|null} */ let ssoAdmins = $state(null);
  async function askLocalOff() {
    ssoAdmins = null;
    confirmLocalOff = true;
    const totals = await Promise.all(
      ['ldap', 'oidc', 'saml'].map((s) => api.get(`/users?is_admin=true&is_active=true&auth_source=${s}&limit=1`).then((r) => r.total ?? 0).catch(() => 0)),
    );
    ssoAdmins = totals.reduce((a, b) => a + b, 0);
  }
  async function setLocalLogin(enabled) {
    authBusy = true;
    authRefusal = '';
    try {
      auth = await api.patch('/admin/auth-settings', { local_login_enabled: enabled });
      toast.success(enabled ? 'Password sign-in is on' : 'Password sign-in is off. People sign in through your providers.');
    } catch (e) {
      authRefusal = sentence(e.message);
    } finally {
      authBusy = false;
      confirmLocalOff = false;
    }
  }

  // ---- test results stay with the provider (on this device) until it changes
  const TESTS = 'oxidocket.admin.providerTests';
  const readTests = () => {
    try {
      return JSON.parse(localStorage.getItem(TESTS) ?? '{}');
    } catch {
      return {};
    }
  };
  let tests = $state(readTests());
  function remember(id, result) {
    tests = { ...tests, [id]: result };
    try {
      localStorage.setItem(TESTS, JSON.stringify(tests));
    } catch {
      /* storage blocked: kept for this visit */
    }
  }
  const lastTest = (p) => {
    const t = tests[p.id];
    // A result for an older version of the provider no longer says anything.
    return t && t.version === p.updated_at ? t : null;
  };
  async function test(p) {
    busy = `${p.id}:test`;
    const stamp = { at: new Date().toISOString(), version: p.updated_at };
    try {
      const r = await api.post(`/admin/auth-providers/${encodeURIComponent(p.id)}/test`);
      remember(p.id, { ok: r.ok, message: r.message, ...stamp });
    } catch (e) {
      remember(p.id, { ok: false, message: e.message, ...stamp });
    } finally {
      busy = '';
    }
  }

  // ---- turn on/off, delete (with impact)
  /** @type {{ p: any, action: 'disable'|'delete', impact: any, loading: boolean, refusal: string } | null} */
  let confirm = $state(null);
  async function ask(p, action) {
    confirm = { p, action, impact: null, loading: true, refusal: '' };
    if (!features.providerImpact) return void (confirm.loading = false);
    try {
      const impact = await api.get(`/admin/auth-providers/${encodeURIComponent(p.id)}/impact`);
      if (confirm?.p.id === p.id) confirm = { ...confirm, impact, loading: false };
    } catch {
      if (confirm?.p.id === p.id) confirm = { ...confirm, loading: false };
    }
  }
  async function enable(p, enabled) {
    busy = `${p.id}:toggle`;
    try {
      const updated = await api.patch(`/admin/auth-providers/${encodeURIComponent(p.id)}`, { enabled });
      providers = byPosition(providers.map((x) => (x.id === p.id ? updated : x)));
      const n = updated.affected_users;
      toast.success(enabled ? `${p.name} is on` : `${p.name} is off${n ? `. ${plural(n, 'person', 'people')} can't sign in until it's back on` : ''}.`);
      return true;
    } catch (e) {
      if (confirm) confirm = { ...confirm, refusal: sentence(e.message) };
      else toast.error(sentence(e.message));
      return false;
    } finally {
      busy = '';
    }
  }
  async function confirmed() {
    const { p, action } = confirm;
    if (action === 'disable') {
      if (await enable(p, false)) confirm = null;
      return;
    }
    busy = `${p.id}:delete`;
    try {
      await api.delete(`/admin/auth-providers/${encodeURIComponent(p.id)}`);
      providers = providers.filter((x) => x.id !== p.id);
      toast.success(`Deleted ${p.name}`);
      confirm = null;
    } catch (e) {
      confirm = { ...confirm, refusal: sentence(e.message) };
    } finally {
      busy = '';
    }
  }

  // ---- create / edit
  let editorOpen = $state(false);
  let editing = $state(null);
  const openEditor = (p = null) => ((editing = p), (editorOpen = true));
  function saved(p) {
    providers = byPosition(providers.some((x) => x.id === p.id) ? providers.map((x) => (x.id === p.id ? p : x)) : [...providers, p]);
  }

  const enabledCount = $derived(providers.filter((p) => p.enabled).length);
</script>

{#snippet copyable(label, value)}
  <div class="url">
    <span class="k">{label}</span>
    <code>{value}</code>
    <IconButton icon="copy" label="Copy {label.toLowerCase()}" size="sm" onclick={() => copyText(value, `${label} copied`)} />
  </div>
{/snippet}

<div class="adm-head">
  <div>
    <h2>Sign-in</h2>
    <p>How people sign in: with a password, through your organisation's single sign-on, or both.</p>
  </div>
  {#if features.authProviders}
    <div class="adm-actions"><Button variant="primary" icon="plus" onclick={() => openEditor()}>Add provider</Button></div>
  {/if}
</div>

{#if !features.authProviders}
  <div class="panel">
    <EmptyState icon="chain" title="Single sign-on isn't available on this server">
      This version of OxiDocket doesn't include sign-in providers, so people sign in with a username and password.
    </EmptyState>
  </div>
{:else}
  {#if auth}
    <section class="panel local" aria-labelledby="h-local">
      <div>
        <h3 id="h-local">Password sign-in</h3>
        <p class="muted">
          {#if auth.local_login_forced}
            Forced on by <code>OXIDOCKET_FORCE_LOCAL_LOGIN</code>, an emergency switch. Remove it once single sign-on works.
          {:else if auth.local_login_enabled}
            People with an OxiDocket password can sign in with it.
          {:else}
            Off: everyone signs in through a provider below.
          {/if}
        </p>
        {#if authRefusal}<p class="ferr" role="alert">{authRefusal}</p>{/if}
      </div>
      <div class="local-act">
        <Lozenge tone={auth.local_login_enabled || auth.local_login_forced ? 'accent' : 'neutral'}>{auth.local_login_enabled || auth.local_login_forced ? 'On' : 'Off'}</Lozenge>
        {#if !auth.local_login_forced}
          <Button size="sm" loading={authBusy} onclick={() => (auth.local_login_enabled ? askLocalOff() : setLocalLogin(true))}>{auth.local_login_enabled ? 'Turn off' : 'Turn on'}</Button>
        {/if}
      </div>
    </section>
  {/if}

  {#if status === 'loading'}
    <div class="panel pad"><Skeleton lines={3} /></div>
  {:else if status === 'error'}
    <div class="panel">
      <EmptyState icon="alert" title="Providers didn't load">
        {#snippet actions()}<Button icon="refresh" onclick={load}>Try again</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if !providers.length}
    <div class="panel">
      <EmptyState icon="chain" title="No single sign-on yet">
        Add your organisation's identity provider so people can sign in with the account they already have.
        {#snippet actions()}<Button variant="primary" icon="plus" onclick={() => openEditor()}>Add provider</Button>{/snippet}
      </EmptyState>
    </div>
  {:else}
    <ul class="list" role="list">
      {#each providers as p (p.id)}
        {@const t = lastTest(p)}
        <li class="panel provider" class:off={!p.enabled}>
          <div class="top">
            <div class="what">
              <h3>{p.name}</h3>
              <span class="muted">{SOURCE_LABELS[p.kind] ?? p.kind}</span>
              <Lozenge tone={p.enabled ? 'accent' : 'neutral'}>{p.enabled ? 'On' : 'Off'}</Lozenge>
            </div>
            <div class="acts">
              <Button size="sm" variant="ghost" loading={busy === `${p.id}:test`} onclick={() => test(p)}>Test</Button>
              <Button size="sm" variant="ghost" onclick={() => openEditor(p)}>Edit</Button>
              <Button size="sm" loading={busy === `${p.id}:toggle`} onclick={() => (p.enabled ? ask(p, 'disable') : enable(p, true))}>{p.enabled ? 'Turn off' : 'Turn on'}</Button>
              <IconButton icon="trash" label="Delete {p.name}" size="sm" onclick={() => ask(p, 'delete')} />
            </div>
          </div>
          {#if t}
            <p class="test" class:ok={t.ok} role="status">
              <Icon name={t.ok ? 'check-circle' : 'alert'} size={15} />
              <span>{t.ok ? 'Test passed' : 'Test failed'}: {t.message} <span class="muted" title={formatDateTime(t.at)}>({relativeTime(t.at)})</span></span>
            </p>
          {/if}
          {#if p.callback_url}{@render copyable(p.kind === 'saml' ? 'Reply (ACS) URL' : 'Redirect URI', p.callback_url)}{/if}
          {#if p.sp_metadata_url}{@render copyable('SP metadata URL', p.sp_metadata_url)}{/if}
          {#if p.sp_entity_id && p.sp_entity_id !== p.sp_metadata_url}{@render copyable('SP entity ID', p.sp_entity_id)}{/if}
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<ProviderEditor bind:open={editorOpen} provider={editing} onsaved={saved} />

<Dialog open={!!confirm} onclose={() => (confirm = null)} size="sm" title={confirm?.action === 'delete' ? `Delete ${confirm?.p.name}?` : `Turn off ${confirm?.p.name}?`}>
  {#if confirm}
    {@const i = confirm.impact}
    {#if confirm.loading}
      <Skeleton lines={2} />
    {:else}
      {#if i?.locks_out_all_admins}
        <div class="adm-note danger" role="alert"><Icon name="alert" size={16} /><span>Every administrator signs in only through {confirm.p.name}, so nobody could administer {confirm.action === 'delete' ? 'OxiDocket' : 'it'} afterwards. Give an administrator a password first.</span></div>
      {:else if i}
        <p>
          {#if i.affected_users}
            <strong>{plural(i.affected_users, 'person', 'people')}</strong>{i.affected_admins ? `, including ${plural(i.affected_admins, 'administrator')},` : ''} {i.affected_users === 1 ? 'signs' : 'sign'} in only through {confirm.p.name} and won't be able to sign in {confirm.action === 'delete' ? 'until you give them a password or link another provider' : 'until you turn it back on'}.
          {:else}
            Nobody signs in only through {confirm.p.name}, so no one loses access.
          {/if}
        </p>
      {:else}
        <p class="muted">People who sign in only through {confirm.p.name} won't be able to sign in {confirm.action === 'delete' ? 'any more' : 'until you turn it back on'}.</p>
      {/if}
      {#if confirm.action === 'delete'}<p class="muted">Their accounts and work stay. This can't be undone.</p>{/if}
      {#if confirm.refusal}<div class="adm-note danger refusal" role="alert"><Icon name="alert" size={16} /><span>{confirm.refusal}</span></div>{/if}
    {/if}
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirm = null)}>Cancel</Button>
    <Button variant="danger" disabled={confirm?.loading || confirm?.impact?.locks_out_all_admins} loading={busy === `${confirm?.p.id}:toggle` || busy === `${confirm?.p.id}:delete`} onclick={confirmed}>
      {confirm?.action === 'delete' ? 'Delete provider' : 'Turn off'}
    </Button>
  {/snippet}
</Dialog>

<Dialog bind:open={confirmLocalOff} size="sm" title="Turn off password sign-in?">
  {#if ssoAdmins === null}
    <Skeleton lines={2} />
  {:else if ssoAdmins === 0}
    <div class="adm-note danger" role="alert">
      <Icon name="alert" size={16} />
      <span>No administrator signs in through a provider, so nobody could administer OxiDocket afterwards. Link an administrator to a provider first.</span>
    </div>
  {:else}
    <p class="muted">
      People will only be able to sign in through {enabledCount ? plural(enabledCount, 'enabled provider') : 'a provider, and none is enabled'}. Anyone without a linked identity is locked out until it's back on. {plural(ssoAdmins, 'administrator')} {ssoAdmins === 1 ? 'signs' : 'sign'} in through a provider.
    </p>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirmLocalOff = false)}>Cancel</Button>
    <Button variant="danger" loading={authBusy} disabled={!enabledCount || !ssoAdmins} onclick={() => setLocalLogin(false)}>Turn off</Button>
  {/snippet}
</Dialog>

<style>
  .pad {
    padding: var(--space-5);
  }
  .local {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-4) var(--space-5);
    margin-bottom: var(--space-4);
  }
  .local p {
    margin-top: var(--space-1);
    max-width: 70ch;
  }
  .local-act {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .ferr {
    color: var(--danger);
    font-weight: var(--weight-medium);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-3);
  }
  .provider {
    display: grid;
    gap: var(--space-2-5);
    padding: var(--space-4) var(--space-5);
  }
  .provider.off .what h3 {
    color: var(--text-muted);
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .what {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .acts {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }
  .test {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    font-size: var(--text-sm);
    color: var(--danger);
  }
  .test.ok {
    color: var(--accent-soft-text);
  }
  .test :global(.icon) {
    flex: none;
    margin-top: 2px;
  }
  .url {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    font-size: var(--text-sm);
  }
  .url .k {
    flex: none;
    width: 130px;
    color: var(--text-muted);
  }
  .url code {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .refusal {
    margin-top: var(--space-3);
  }
  @media (max-width: 640px) {
    .url {
      flex-wrap: wrap;
    }
    .url .k {
      width: 100%;
    }
    .local {
      flex-direction: column;
      align-items: flex-start;
    }
  }
</style>
