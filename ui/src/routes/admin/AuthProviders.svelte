<script>
  // Sign-in providers (SSO). The section appears only when the server offers
  // /admin/auth-providers (feature-detected from the OpenAPI document); until
  // then this explains why it's empty. This screen lists providers, switches
  // them on and off and tests them; creating and editing them is the
  // extension point for the SSO console.
  import Button from '../../components/Button.svelte';
  import Lozenge from '../../components/Lozenge.svelte';
  import Skeleton from '../../components/Skeleton.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import { api, itemsOf } from '../../lib/api.js';
  import { toast } from '../../state/toasts.svelte.js';
  import { SOURCE_LABELS } from './lib/users.js';

  /** @type {{ features: { authProviders: boolean } }} */
  let { features } = $props();

  let providers = $state([]);
  let status = $state('loading');
  let busy = $state('');

  $effect(() => {
    if (!features.authProviders) return;
    api
      .get('/admin/auth-providers')
      .then((r) => ((providers = itemsOf(r).sort((a, b) => (a.position ?? 0) - (b.position ?? 0))), (status = 'ready')))
      .catch(() => (status = 'error'));
  });

  async function setEnabled(p, enabled) {
    busy = `${p.id}:toggle`;
    try {
      const updated = await api.patch(`/admin/auth-providers/${encodeURIComponent(p.id)}`, { enabled });
      providers = providers.map((x) => (x.id === p.id ? updated : x));
      toast.success(`${p.name} is ${enabled ? 'on' : 'off'}`);
    } catch (e) {
      toast.error(e.message);
    } finally {
      busy = '';
    }
  }
  async function test(p) {
    busy = `${p.id}:test`;
    try {
      const r = await api.post(`/admin/auth-providers/${encodeURIComponent(p.id)}/test`);
      (r.ok ? toast.success : toast.error)(`${p.name}: ${r.message}`);
    } catch (e) {
      toast.error(e.message);
    } finally {
      busy = '';
    }
  }
</script>

<div class="adm-head">
  <div>
    <h2>Sign-in providers</h2>
    <p>Single sign-on through LDAP, OpenID Connect or SAML, shown as buttons on the sign-in page.</p>
  </div>
</div>

{#if !features.authProviders}
  <div class="panel">
    <EmptyState icon="chain" title="Single sign-on isn't available on this server">
      This version of OxiDocket doesn't include sign-in providers yet, so people sign in with a username and password. When an update adds them, they'll be managed here.
    </EmptyState>
  </div>
{:else if status === 'loading'}
  <div class="panel pad"><Skeleton lines={3} /></div>
{:else if status === 'error'}
  <div class="panel"><EmptyState icon="alert" title="Providers didn't load" /></div>
{:else if !providers.length}
  <div class="panel"><EmptyState icon="chain" title="No sign-in providers yet">People sign in with a username and password. Add a provider through the API to offer single sign-on.</EmptyState></div>
{:else}
  <ul class="list panel" role="list">
    {#each providers as p (p.id)}
      <li>
        <div class="what">
          <strong>{p.name}</strong>
          <span class="muted">{SOURCE_LABELS[p.kind] ?? p.kind}</span>
          <Lozenge tone={p.enabled ? 'accent' : 'neutral'}>{p.enabled ? 'On' : 'Off'}</Lozenge>
          {#if p.callback_url}<span class="adm-sub">Callback <span class="mono">{p.callback_url}</span></span>{/if}
        </div>
        <div class="acts">
          <Button size="sm" variant="ghost" loading={busy === `${p.id}:test`} onclick={() => test(p)}>Test</Button>
          <Button size="sm" loading={busy === `${p.id}:toggle`} onclick={() => setEnabled(p, !p.enabled)}>{p.enabled ? 'Turn off' : 'Turn on'}</Button>
        </div>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .pad {
    padding: var(--space-5);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-4) var(--space-5);
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .what {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }
  .what .adm-sub {
    flex-basis: 100%;
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    gap: var(--space-1);
  }
</style>
