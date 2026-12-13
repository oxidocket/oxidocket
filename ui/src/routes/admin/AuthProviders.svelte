<!-- SPDX-License-Identifier: MPL-2.0 -->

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
  import { toast } from '../../state/toasts.svelte.js';
  import { sentence, SOURCE_LABELS } from './lib/users.js';
  import { plural } from './lib/text.js';
  import { impactVerdict } from './lib/signin.js';
  import ImpactNote from './parts/ImpactNote.svelte';
  import TestNote from './parts/TestNote.svelte';
  import EndpointUrls from './parts/EndpointUrls.svelte';
  import { carryTest, enableWarning, lastTest as lastTestOf, readTests, rememberTest, runTest } from './lib/providers.js';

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
  // Before password sign-in goes off, the server's dry run says who would be
  // locked out; a failed check blocks (impactVerdict), and the server refuses
  // a change that leaves no administrator a way in (409, shown in the dialog).
  /** @type {ReturnType<typeof impactVerdict> | null} */ let localVerdict = $state(null);
  async function askLocalOff() {
    localVerdict = null;
    authRefusal = '';
    confirmLocalOff = true;
    const impact = await api.get('/admin/auth-settings/impact?local_login_enabled=false').catch((e) => e);
    localVerdict = impactVerdict(impact);
  }
  async function setLocalLogin(enabled) {
    authBusy = true;
    authRefusal = '';
    try {
      auth = await api.patch('/admin/auth-settings', { local_login_enabled: enabled });
      toast.success(enabled ? 'Password sign-on is on' : 'Password sign-on is off. People sign on through your providers.');
      confirmLocalOff = false;
    } catch (e) {
      authRefusal = sentence(e.message);
      if (!confirmLocalOff) toast.error(authRefusal);
    } finally {
      authBusy = false;
    }
  }

  // ---- test results stay with the provider (on this device) until it changes
  let tests = $state(readTests());
  const remember = (p, result) => (tests = rememberTest(tests, p, result));
  const lastTest = (p) => lastTestOf(tests, p);
  async function test(p) {
    busy = `${p.id}:test`;
    const result = await runTest(api, p);
    remember(p, result);
    busy = '';
    return result;
  }

  // ---- turn on/off, delete (with impact)
  // Turning on a provider that hasn't passed a test asks first (action
  // 'enable', with the reason in `warning`).
  /** @type {{ p: any, action: 'disable'|'delete'|'enable', verdict: any, refusal: string, warning?: string } | null} */
  let confirm = $state(null);
  async function ask(p, action) {
    confirm = { p, action, verdict: null, refusal: '' };
    const impact = await api.get(`/admin/auth-providers/${encodeURIComponent(p.id)}/impact`).catch((e) => e);
    if (confirm?.p.id === p.id) confirm = { ...confirm, verdict: impactVerdict(impact) };
  }
  async function enable(p, enabled) {
    busy = `${p.id}:toggle`;
    try {
      const updated = await api.patch(`/admin/auth-providers/${encodeURIComponent(p.id)}`, { enabled });
      providers = byPosition(providers.map((x) => (x.id === p.id ? updated : x)));
      // Turning it on or off doesn't change what the test checked.
      tests = carryTest(tests, p, updated);
      const n = updated.affected_users;
      toast.success(enabled ? `${p.name} is on` : `${p.name} is off${n ? `. ${plural(n, 'person', 'people')} can't sign on until it's back on` : ''}.`);
      return true;
    } catch (e) {
      if (confirm) confirm = { ...confirm, refusal: sentence(e.message) };
      else toast.error(sentence(e.message));
      return false;
    } finally {
      busy = '';
    }
  }
  function turnOn(p) {
    const warning = enableWarning(lastTest(p));
    if (warning) confirm = { p, action: 'enable', verdict: null, refusal: '', warning };
    else enable(p, true);
  }
  async function testFromConfirm() {
    const { p } = confirm;
    const result = await test(p);
    if (confirm?.p.id === p.id) confirm = { ...confirm, warning: enableWarning(lastTest(p)) ?? '' };
    return result;
  }
  async function confirmed() {
    const { p, action } = confirm;
    if (action === 'enable') {
      if (await enable(p, true)) confirm = null;
      return;
    }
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
  /** After a save; `result` is the test run right after creating it. */
  function saved(p, result) {
    if (result) remember(p, result);
    providers = byPosition(providers.some((x) => x.id === p.id) ? providers.map((x) => (x.id === p.id ? p : x)) : [...providers, p]);
  }

  const enabledCount = $derived(providers.filter((p) => p.enabled).length);
</script>

<div class="adm-head">
  <div>
    <h2>Sign-on</h2>
    <p>How people sign on: with a password, through your organization's single sign-on, or both.</p>
  </div>
  {#if features.authProviders}
    <div class="adm-actions"><Button variant="primary" icon="plus" onclick={() => openEditor()}>Add provider</Button></div>
  {/if}
</div>

{#if !features.authProviders}
  <div class="panel">
    <EmptyState icon="chain" title="Single sign-on isn't available on this server">
      This server doesn't include sign-on providers, so people sign on with a username and password.
    </EmptyState>
  </div>
{:else}
  {#if auth}
    <section class="panel local" aria-labelledby="h-local">
      <div>
        <h3 id="h-local">Password sign-on</h3>
        <p class="muted">
          {#if auth.local_login_forced}
            Forced on by <code>OXIDOCKET_FORCE_LOCAL_LOGIN</code>, an emergency switch. Remove it once single sign-on works.
          {:else if auth.local_login_enabled}
            People who have a password here can sign on with it.
          {:else}
            Off: everyone signs on through a provider below.
          {/if}
        </p>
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
        Add your organization's identity provider so people can sign on with the account they already have.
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
              <Button size="sm" loading={busy === `${p.id}:toggle`} onclick={() => (p.enabled ? ask(p, 'disable') : turnOn(p))}>{p.enabled ? 'Turn off' : 'Turn on'}</Button>
              <IconButton icon="trash" label="Delete {p.name}" size="sm" onclick={() => ask(p, 'delete')} />
            </div>
          </div>
          {#if t}<TestNote test={t} last onretest={busy === `${p.id}:test` ? null : () => test(p)} />{/if}
          <EndpointUrls kind={p.kind} urls={p} />
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<ProviderEditor bind:open={editorOpen} provider={editing} onsaved={saved} lastTest={editing ? lastTest(editing) : null} />

<Dialog open={!!confirm} onclose={() => (confirm = null)} size="sm" title={confirm?.action === "delete" ? `Delete ${confirm?.p.name}?` : confirm?.action === "enable" ? `Turn on ${confirm?.p.name}?` : `Turn off ${confirm?.p.name}?`}>
  {#if confirm?.action === "enable"}
    {@const t = lastTest(confirm.p)}
    {#if confirm.warning}<div class="adm-note warn" role="note"><Icon name="alert" size={16} /><span>{confirm.warning}</span></div>{/if}
    {#if t}<TestNote test={t} />{/if}
    {#if confirm.refusal}<div class="adm-note danger refusal" role="alert"><Icon name="alert" size={16} /><span>{confirm.refusal}</span></div>{/if}
  {:else if confirm}
    <ImpactNote verdict={confirm.verdict} until={confirm.action === "delete" ? "until you give them a password or link another provider" : "until you turn it back on"} />
    {#if confirm.action === "delete" && confirm.verdict}<p class="muted">Their accounts and work stay. This can't be undone.</p>{/if}
    {#if confirm.refusal}<div class="adm-note danger refusal" role="alert"><Icon name="alert" size={16} /><span>{confirm.refusal}</span></div>{/if}
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirm = null)}>Cancel</Button>
    {#if confirm?.action === "enable"}
      <Button loading={busy === `${confirm.p.id}:test`} onclick={testFromConfirm}>Test now</Button>
      <Button variant={confirm.warning ? "danger" : "primary"} loading={busy === `${confirm.p.id}:toggle`} onclick={confirmed}>{confirm.warning ? "Turn on anyway" : "Turn on"}</Button>
    {:else}
    <Button variant="danger" disabled={!confirm?.verdict || confirm.verdict.blocked} loading={busy === `${confirm?.p.id}:toggle` || busy === `${confirm?.p.id}:delete`} onclick={confirmed}>
      {confirm?.action === "delete" ? "Delete provider" : "Turn off"}
    </Button>
    {/if}
  {/snippet}
</Dialog>

<Dialog bind:open={confirmLocalOff} size="sm" title="Turn off password sign-on?">
  <p class="muted lead">People will only be able to sign on through {enabledCount ? plural(enabledCount, "enabled provider") : "a provider, and none is enabled"}.</p>
  <ImpactNote verdict={localVerdict} until="until password sign-on is back on" />
  {#if authRefusal}<div class="adm-note danger refusal" role="alert"><Icon name="alert" size={16} /><span>{authRefusal}</span></div>{/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirmLocalOff = false)}>Cancel</Button>
    <Button variant="danger" loading={authBusy} disabled={!localVerdict || localVerdict.blocked} onclick={() => setLocalLogin(false)}>Turn off</Button>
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
  .refusal {
    margin-top: var(--space-3);
  }
  .lead {
    margin-bottom: var(--space-3);
  }
  @media (max-width: 640px) {
    .local {
      flex-direction: column;
      align-items: flex-start;
    }
  }
</style>
