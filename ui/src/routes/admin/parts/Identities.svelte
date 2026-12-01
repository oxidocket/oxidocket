<script>
  // External (SSO) identities linked to an account. Rendered only when the
  // server offers /admin/users/{id}/identities (feature-detected).
  import Button from '../../../components/Button.svelte';
  import Dialog from '../../../components/Dialog.svelte';
  import Input from '../../../components/Input.svelte';
  import Select from '../../../components/Select.svelte';
  import Skeleton from '../../../components/Skeleton.svelte';
  import { api, ApiError, itemsOf } from '../../../lib/api.js';
  import { toast } from '../../../state/toasts.svelte.js';
  import { explainUserError, SOURCE_LABELS } from '../lib/users.js';

  /** @type {{ user: any, onchanged: (u: any) => void }} */
  let { user, onchanged } = $props();

  let items = $state([]);
  let status = $state('loading');
  const base = $derived(`/admin/users/${encodeURIComponent(user.id)}/identities`);

  function load() {
    api
      .get(base)
      .then((r) => ((items = itemsOf(r)), (status = 'ready')))
      .catch(() => (status = 'error'));
  }
  $effect(load);

  async function unlink(i) {
    try {
      await api.delete(`${base}/${encodeURIComponent(i.provider_id)}`);
      items = items.filter((x) => x !== i);
      onchanged({ auth_source: 'local' });
      toast.success(`Unlinked ${i.provider_name ?? 'the provider'}. Set a password so they can sign in.`);
    } catch (e) {
      toast.error(explainUserError(e, 'unlink this identity'));
    }
  }

  // ---- link
  let linkOpen = $state(false);
  let providers = $state([]);
  let providerId = $state('');
  let subject = $state('');
  let errors = $state({});
  let linking = $state(false);
  async function openLink() {
    errors = {};
    subject = '';
    linkOpen = true;
    providers = itemsOf(await api.get('/admin/auth-providers').catch(() => []));
    providerId = providers[0]?.id ?? '';
  }
  async function link(e) {
    e.preventDefault();
    linking = true;
    errors = {};
    try {
      const created = await api.post(base, { provider_id: providerId, subject: subject.trim() });
      items = [created];
      onchanged({ auth_source: created.kind });
      linkOpen = false;
      toast.success(`Linked. ${user.display_name || user.username} now signs in with ${created.provider_name ?? 'that provider'}.`);
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) errors = err.fieldErrors;
      else toast.error(explainUserError(err, 'link this identity'));
    } finally {
      linking = false;
    }
  }
</script>

<section class="adm-block" aria-labelledby="ud-sso">
  <div class="head">
    <h3 id="ud-sso">Single sign-on</h3>
    {#if status === 'ready' && !items.length}<Button size="sm" variant="ghost" icon="chain" onclick={openLink}>Link identity</Button>{/if}
  </div>
  {#if status === 'loading'}
    <Skeleton lines={1} />
  {:else if status === 'error'}
    <p class="muted">Linked identities didn't load.</p>
  {:else if !items.length}
    <p class="muted">No external identity. They sign in with a password.</p>
  {:else}
    <ul role="list">
      {#each items as i (i.provider_id)}
        <li>
          <div>
            <strong>{i.provider_name ?? 'Deleted provider'}</strong> <span class="muted">({SOURCE_LABELS[i.kind] ?? i.kind})</span>
            <span class="adm-sub mono">{i.subject}</span>
          </div>
          <Button size="sm" variant="ghost" onclick={() => unlink(i)}>Unlink</Button>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<Dialog bind:open={linkOpen} title="Link an external identity" description="They'll sign in through the provider from now on. Their password is removed and they're signed out everywhere.">
  {#if !providers.length}
    <p class="muted">No sign-in providers are configured yet.</p>
  {:else}
    <form id="link-id" class="form" onsubmit={link} novalidate>
      <Select label="Provider" bind:value={providerId} options={providers.map((p) => ({ value: p.id, label: `${p.name} (${SOURCE_LABELS[p.kind] ?? p.kind})` }))} error={errors.provider_id} />
      <Input label="Subject" bind:value={subject} error={errors.subject} hint="Their ID at the provider: the OIDC sub, SAML NameID, or LDAP entryUUID." spellcheck="false" />
    </form>
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (linkOpen = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form="link-id" loading={linking} disabled={!providers.length}>Link identity</Button>
  {/snippet}
</Dialog>

<style>
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-3);
  }
  .head h3 {
    margin: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }
  .form {
    display: grid;
    gap: var(--space-4);
  }
</style>
